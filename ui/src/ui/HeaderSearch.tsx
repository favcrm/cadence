import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type KeyboardEvent, type Ref } from "react";
import { createPortal } from "react-dom";
import { wiki } from "../features/wiki/api";
import { hitKind, type SearchHit } from "../features/wiki/search";
import { discoveryRoute, useWikiDiscovery } from "../features/wiki/discovery";
import { parentPath } from "../features/wiki/paths";
import { onPrivateReadsPaused } from "../lib/privateSession";
import { issuePath } from "../features/issues/model";
import { contextHref } from "../features/projects/contextRoute";
import { navigate } from "../lib/useLocation";
import type { Route } from "../lib/router";
import type { IssueCard } from "../lib/types";
import type { Resource } from "../lib/cacheCore";
import { useMaybeResource } from "../lib/useResource";
import Link from "./Link";
import { IconClose, IconSearch } from "./icons";
import { useTranslate } from "../lib/locale";

/** Results shown per group; the list discloses when it is cut. */
const LIMIT = 8;
/** Quiet time before a Knowledge query, so typing does not query per key. */
const DEBOUNCE_MS = 250;

/** Fills `{name}` placeholders in a catalog sentence; values are inserted literally. */
function fill(text: string, slots: Record<string, string>): string {
  return text.replace(/\{(\w+)\}/g, (match, name: string) => slots[name] ?? match);
}

/** A Wiki reply belongs to one query; anything else is ignored at render. */
type WikiState =
  | { status: "idle"; key: string }
  | { status: "loading"; key: string }
  | { status: "ok"; key: string; hits: SearchHit[] }
  | { status: "error"; key: string; message: string };

interface Row {
  href: string;
  title: string;
  meta: string;
  snippet?: string;
}

/** Rank card-field matches while preserving their original order within a rank. */
function rankIssues(issues: IssueCard[], query: string): { matches: IssueCard[]; ambiguous: boolean; compactQuery: boolean } {
  const q = query.trim().toLowerCase();
  if (!q) return { matches: [], ambiguous: false, compactQuery: false };
  const separated = /^([a-z][a-z0-9]{0,15})(?:[\t\n\v\f\r ]+|[\t\n\v\f\r ]*[-\u2010-\u2014][\t\n\v\f\r ]*)([0-9]{1,9})$/.exec(q);
  const candidate = separated ? `${separated[1]}-${separated[2]}` : null;
  const compact = /^[a-z][a-z0-9]*[0-9]$/.test(q);
  const scored: [number, IssueCard][] = [];
  let compactExact = 0;
  for (const card of issues) {
    const id = card.id.toLowerCase();
    const compactId = compact ? id.replace("-", "") : "";
    if (compact && compactId === q) compactExact++;
    let rank = 0;
    if (id === q) rank = 1;
    else if (id === candidate || (compact && compactId === q)) rank = 2;
    else if (id.startsWith(q) || (candidate !== null && id.startsWith(candidate)) || (compact && compactId.startsWith(q))) rank = 3;
    else if (card.title.toLowerCase().includes(q)) rank = 4;
    else if ([card.owner ?? "", ...(card.tags ?? [])].join(" ").toLowerCase().includes(q)) rank = 5;
    if (rank) scored.push([rank, card]);
  }
  return { matches: scored.sort((a, b) => a[0] - b[0]).map(([, card]) => card), ambiguous: compactExact > 1, compactQuery: compact };
}

/** The card's real status and type, so finished, dropped and container work reads as itself. */
function issueMeta(card: IssueCard, t: (english: string) => string): string {
  const parts = [card.project, t(card.status), card.container ? t("container") : null, card.work?.type ? t(card.work.type) : null];
  return parts.filter(Boolean).join(" · ");
}
export interface HeaderSearchHandle {
  openWiki(trigger: HTMLElement): void;
}

export function searchShortcutHint(): string {
  return /Mac|iPhone|iPad|iPod/.test(navigator.platform) ? "⌘ K" : "Ctrl K";
}

/**
 * Workspace-wide search over loaded issue cards and the existing Wiki search.
 * Each group keeps its own loading, error and empty state.
 */
export default function HeaderSearch({
  issueCatalog,
  navHref,
  noWiki = false,
  wikiDiscovery = false,
  ref,
}: {
  issueCatalog: Resource<IssueCard[]>;
  navHref: (route: Route) => string;
  /** The board does not serve /api/wiki (see wikiAvailable); the Knowledge group is absent there. */
  noWiki?: boolean;
  wikiDiscovery?: boolean;
  ref?: Ref<HeaderSearchHandle>;
}) {
  const t = useTranslate();
  const inWikiMode = wikiDiscovery && !noWiki;
  const label = t(inWikiMode ? "Search wiki" : noWiki ? "Search issues" : "Search workspace");
  const shortcut = searchShortcutHint();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [selection, setSelection] = useState<{ href: string; explicit: boolean } | null>(null);
  const [tooltipDismissed, setTooltipDismissed] = useState(false);
  const [wikiState, setWikiState] = useState<WikiState>({ status: "idle", key: "" });
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const dialogRef = useRef<HTMLElement | null>(null);
  const returnFocusRef = useRef(false);
  const invokedByRef = useRef<HTMLElement | null>(null);
  const requestRef = useRef(0);
  const trimmed = query.trim();
  const discovery = useWikiDiscovery(trimmed, open && inWikiMode, DEBOUNCE_MS);
  const searchIssues = open && !inWikiMode;
  const issues = useMaybeResource(searchIssues ? issueCatalog : null) ?? issueCatalog.get();
  useEffect(() => {
    if (searchIssues) void issueCatalog.revalidate();
  }, [issueCatalog, searchIssues]);

  const openSearch = useCallback((trigger?: HTMLElement) => {
    invokedByRef.current = trigger ?? triggerRef.current;
    if (inWikiMode) setQuery("");
    setSelection(null);
    setOpen(true);
  }, [inWikiMode]);
  useImperativeHandle(ref, () => ({ openWiki: openSearch }), [openSearch]);
  useEffect(() => onPrivateReadsPaused(() => {
    requestRef.current += 1;
    setWikiState({ status: "idle", key: "" });
    setQuery("");
    setSelection(null);
  }), []);

  const updateQuery = (value: string) => {
    setQuery(value);
    setSelection(null);
  };

  // Cmd/Ctrl+K opens the dialog, or refocuses it when already open.
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || !(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== "k") return;
      e.preventDefault();
      if (open) inputRef.current?.focus();
      // A different modal already owns the board's keyboard focus.
      else if (!document.querySelector("dialog:modal, [aria-modal='true']")) {
        openSearch();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, openSearch]);

  // While open, focus that leaves the dialog (Tab, pointer or script) returns to the query.
  useEffect(() => {
    if (!open) return;
    const onFocusIn = (e: FocusEvent) => {
      const dialog = dialogRef.current;
      if (dialog && e.target instanceof Node && !dialog.contains(e.target)) inputRef.current?.focus();
    };
    document.addEventListener("focusin", onFocusIn);
    return () => document.removeEventListener("focusin", onFocusIn);
  }, [open]);

  // Dismissal returns focus to the launcher once the dialog has unmounted.
  useEffect(() => {
    if (open || !returnFocusRef.current) return;
    returnFocusRef.current = false;
    const opener = invokedByRef.current;
    (opener?.getClientRects().length ? opener : triggerRef.current)?.focus();
  }, [open]);

  useEffect(() => {
    if (open) inputRef.current?.focus();
  }, [open]);

  // Knowledge: debounce typing and drop replies superseded by a newer query.
  useEffect(() => {
    requestRef.current += 1;
    if (!open || !trimmed || noWiki || inWikiMode) {
      setWikiState({ status: "idle", key: trimmed });
      return;
    }
    setWikiState({ status: "loading", key: trimmed });
    const id = requestRef.current;
    const timer = window.setTimeout(() => {
      if (id !== requestRef.current) return;
      wiki
        .search(trimmed)
        .then((resp) => {
          if (id !== requestRef.current) return;
          setWikiState({ status: "ok", key: trimmed, hits: resp.hits ?? resp.results ?? [] });
        })
        .catch((e: unknown) => {
          if (id !== requestRef.current) return;
          setWikiState({ status: "error", key: trimmed, message: e instanceof Error ? e.message : String(e) });
        });
    }, DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [open, trimmed, noWiki, inWikiMode]);

  const { matches: issueMatches, ambiguous, compactQuery } = useMemo(
    () => rankIssues(inWikiMode ? [] : issues.data ?? [], trimmed),
    [inWikiMode, issues.data, trimmed],
  );
  const issueShown = issueMatches.slice(0, LIMIT);
  const knowledge = noWiki || inWikiMode
    ? { status: "idle" as const }
    : wikiState.key === trimmed
      ? wikiState
      : { status: "loading" as const };
  const hitCount = knowledge.status === "ok" ? knowledge.hits.length : 0;
  const hitShown = knowledge.status === "ok" ? knowledge.hits.slice(0, LIMIT) : [];

  const issueRows: Row[] = issueShown.map((card) => ({
    href: issuePath(card.project, card.id),
    title: `${card.id} ${card.title}`,
    meta: issueMeta(card, t),
  }));
  const hitRows: Row[] = hitShown.map((hit) => {
    const project = hit.path.startsWith("projects/") ? hit.path.split("/")[1] : null;
    return {
      href: project !== null
        ? contextHref(project, { screen: "wiki", mode: "browse", path: hit.path, query: null })
        : navHref({ screen: "wiki", mode: "browse", path: hit.path, query: null }),
      title: hit.name,
      meta: `${project ?? t("wiki")} · ${t(hitKind(hit) ?? "file")} · ${hit.path}`,
      snippet: hit.snippet,
    };
  });
  const discoveryRows: Row[] = discovery.state.status === "ok" ? discovery.state.rows.map((row) => ({
    href: navHref(discoveryRoute(row)),
    title: row.title,
    meta: row.kind === "page" ? parentPath(row.path) || "/" : `${t("Version")} ${row.version}`,
  })) : [];
  const rows = inWikiMode ? discoveryRows : [...issueRows, ...hitRows];

  const requiresExplicit = !inWikiMode && (ambiguous || (compactQuery && issues.data === null && issues.status !== "failed"));
  const selected = selection && (!requiresExplicit || selection.explicit) ? selection : null;
  const defaultActive = rows.length > 0 && !requiresExplicit ? 0 : -1;
  const active = selected ? rows.findIndex((row) => row.href === selected.href) : defaultActive;
  const setActive = (index: number, explicit = true) => {
    const row = rows[index];
    if (row) setSelection({ href: row.href, explicit });
  };
  const hoverRow = requiresExplicit ? undefined : (index: number) => setActive(index, false);

  const close = () => {
    returnFocusRef.current = true;
    setOpen(false);
  };

  const choose = (row: Row | undefined) => {
    if (!row) return;
    setOpen(false);
    navigate(row.href);
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key === "Escape") {
      e.preventDefault();
      close();
      return;
    }
    if (e.key === "Tab") {
      // Tab wraps between the dialog's controls and result links.
      const items = Array.from(dialogRef.current?.querySelectorAll<HTMLElement>("input:not([disabled]), button:not([disabled]), a[href]") ?? []);
      const first = items[0];
      const last = items[items.length - 1];
      if (!first) return;
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
      return;
    }
    // Arrows and Enter drive the selection only from the query. A focused result link keeps its native Enter, modifier and new-tab behaviour.
    if (e.target !== inputRef.current) return;
    if (rows.length && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
      e.preventDefault();
      const index = Math.max(0, Math.min(rows.length - 1, active + (e.key === "ArrowDown" ? 1 : -1)));
      setActive(index);
      document.getElementById(`header-search-row-${index}`)?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter" && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey && rows[active]) {
      e.preventDefault();
      choose(rows[active]);
    }
  };

  const truncated = issueMatches.length > LIMIT || hitCount > LIMIT;

  return (
    <>
      <span
        className="header-control-wrap header-search-entry"
        data-tooltip-hidden={open || tooltipDismissed || undefined}
        onMouseLeave={() => setTooltipDismissed(false)}
        onBlur={() => setTooltipDismissed(false)}
      >
        <button
          ref={triggerRef}
          type="button"
          className="header-icon header-search-icon text-ink-400"
          aria-label={label}
          aria-haspopup="dialog"
          aria-expanded={open}
          aria-controls={open ? "header-search-dialog" : undefined}
          aria-keyshortcuts="Control+K Meta+K"
          onClick={(event) => openSearch(event.currentTarget)}
          onKeyDown={(e) => { if (e.key === "Escape") setTooltipDismissed(true); }}
        >
          <IconSearch size={16} />
        </button>
        <span className="header-tooltip" aria-hidden="true">{label} <kbd>{shortcut}</kbd></span>
      </span>

      {open && createPortal(
        <div className="header-search-wrap" role="presentation">
          <div className="header-search-scrim" onClick={close} />
          <section
            id="header-search-dialog"
            ref={dialogRef}
            className="card header-search-dialog"
            role="dialog"
            aria-modal="true"
            aria-label={t(inWikiMode ? "Search wiki" : noWiki ? "Search issues" : "Search issues and knowledge")}
            onKeyDown={onKeyDown}
          >
            <div className="header-search-controls">
              <IconSearch size={18} className="header-search-query-icon" />
              <input
                ref={inputRef}
                className="header-search-input"
                type="text"
                inputMode="search"
                autoComplete="off"
                spellCheck={false}
                role="combobox"
                aria-expanded={rows.length > 0}
                aria-controls="header-search-results"
                aria-activedescendant={rows[active] ? `header-search-row-${active}` : undefined}
                aria-autocomplete="list"
                aria-label={label}
                placeholder={t(inWikiMode ? "Search pages and files…" : noWiki ? "Search issues…" : "Search workspace…")}
                value={query}
                onChange={(e) => updateQuery(e.target.value)}
              />
              {query && (
                <button type="button" className="header-icon header-search-action header-search-clear" onClick={() => {
                  inputRef.current?.focus();
                  updateQuery("");
                }}>
                  {t("Clear")}
                </button>
              )}
              <button type="button" className="header-icon header-search-action" aria-label={t("Close search")} onClick={close}>
                <IconClose size={16} />
              </button>
            </div>

            {inWikiMode ? (
              <div id="header-search-results" className="header-search-body header-search-results">
                <section aria-labelledby="header-search-wiki-h">
                  <h3 id="header-search-wiki-h" className="slabel">{t(trimmed ? "Search results" : "Recently updated")}</h3>
                  {discovery.state.status === "loading" ? <p role="status" className="text-label text-ink-400">{t(trimmed ? "Searching knowledge…" : "Loading recent pages…")}</p>
                    : discovery.state.status === "error" ? <p role="alert" className="text-label text-fail">
                      {t("Wiki search failed.")} <button type="button" className="lnk" onClick={() => {
                        inputRef.current?.focus();
                        discovery.retry();
                      }}>{t("Retry")}</button>
                    </p>
                    : discoveryRows.length === 0 ? <p className="text-label text-ink-400">{t(trimmed ? "No wiki results." : "No recently updated pages.")}</p>
                    : <ResultList rows={discoveryRows} offset={0} active={active} onHover={hoverRow} onFocus={setActive} onPick={choose} />}
                </section>
                <Link className="text-accent hover:underline" href={navHref({ screen: "wiki", mode: "search", path: null, query: trimmed || null })} onClick={(event) => {
                  if (event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) setOpen(false);
                }}>{t("Full-text search")}</Link>
              </div>
            ) : !trimmed ? (
              <div id="header-search-results" className="header-search-body header-search-guide">
                <p className="font-semibold">{t(noWiki ? "Find an issue" : "Find an issue or Wiki page")}</p>
                <p className="text-ink-400">{t("Search issues by ID, title, owner, or tag. Descriptions and comments are not searched.")}</p>
                <p className="text-ink-400">{t("For example, CAD-123 or CAD123.")}</p>
              </div>
            ) : (
              <div id="header-search-results" className="header-search-body header-search-results">
                <section aria-labelledby="header-search-issues-h">
                  <h3 id="header-search-issues-h" className="slabel">{t("Issues")}</h3>
                  {ambiguous && <p className="text-label text-ink-400">{t("More than one issue matches this ID. Select a result or type the ID with its hyphen.")}</p>}
                  {issues.status === "failed" && issues.data === null ? (
                    <p className="text-label text-fail" role="alert">{issues.error ? fill(t("Issues could not load: {error}"), { error: issues.error }) : t("Issues could not load.")}</p>
                  ) : issues.data === null ? (
                    <p className="text-label text-ink-400">{t("Loading issues…")}</p>
                  ) : (
                    <>
                      {issues.error !== null && (
                        <p className="text-label text-fail" role="alert">
                          {fill(t("Issue list could not refresh: {error}. Matches below come from the last loaded list."), { error: issues.error })}
                        </p>
                      )}
                      {issueMatches.length === 0 ? (
                        <p className="text-label text-ink-400">{fill(t("No issues match “{q}”."), { q: trimmed })}</p>
                      ) : (
                        <ResultList rows={issueRows} offset={0} active={active} onHover={hoverRow} onFocus={setActive} onPick={choose} />
                      )}
                    </>
                  )}
                </section>

                {!noWiki && <section aria-labelledby="header-search-knowledge-h">
                  <h3 id="header-search-knowledge-h" className="slabel">{t("Knowledge")}</h3>
                  {knowledge.status === "loading" || knowledge.status === "idle" ? (
                    <p className="text-label text-ink-400">{t("Searching knowledge…")}</p>
                  ) : knowledge.status === "error" ? (
                    <p className="text-label text-fail" role="alert">
                      {fill(t("Knowledge search failed: {message}. Issue matches above are unaffected."), { message: knowledge.message })}
                    </p>
                  ) : hitCount === 0 ? (
                    <p className="text-label text-ink-400">{fill(t("No knowledge matches “{q}”."), { q: trimmed })}</p>
                  ) : (
                    <ResultList rows={hitRows} offset={issueRows.length} active={active} onHover={hoverRow} onFocus={setActive} onPick={choose} />
                  )}
                </section>}

                {truncated && (
                  <p className="text-label text-ink-400">{fill(t("Showing the first {n} of each group. Refine your search to narrow results."), { n: String(LIMIT) })}</p>
                )}
              </div>
            )}
            <footer className="header-search-footer">
              <span>{t(inWikiMode ? "Wiki" : "Workspace-wide")}</span>
              <span className="header-search-keys" aria-hidden="true">
                <span><kbd>↑</kbd> <kbd>↓</kbd> {t("Navigate")}</span>
                <span><kbd>↵</kbd> {t("Open")}</span>
                <span><kbd>Esc</kbd> {t("Close")}</span>
              </span>
            </footer>
          </section>
        </div>,
        document.body,
      )}
    </>
  );
}

function ResultList({
  rows,
  offset,
  active,
  onHover,
  onFocus,
  onPick,
}: {
  rows: Row[];
  offset: number;
  active: number;
  onHover?: (index: number) => void;
  onFocus: (index: number) => void;
  onPick: (row: Row) => void;
}) {
  return (
    <ul className="header-search-list" role="listbox">
      {rows.map((row, i) => {
        const index = offset + i;
        return (
          <li
            key={row.href}
            id={`header-search-row-${index}`}
            role="option"
            aria-selected={active === index}
            className={`header-search-row${active === index ? " is-active" : ""}`}
            onMouseEnter={onHover ? () => onHover(index) : undefined}
            onFocus={() => onFocus(index)}
          >
            <Link
              href={row.href}
              className="header-search-link"
              onClick={(e) => {
                if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
                  e.preventDefault();
                  onPick(row);
                }
              }}
            >
              <span className="header-search-title">{row.title}</span>
              <span className="header-search-meta text-micro text-ink-500">{row.meta}</span>
              {row.snippet && <span className="header-search-snippet text-micro text-ink-400">{row.snippet}</span>}
            </Link>
          </li>
        );
      })}
    </ul>
  );
}
