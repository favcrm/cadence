import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Route } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import { useTranslate } from "../../lib/locale";
import PageState from "../../ui/PageState";
import {
  blobPage,
  isMissingWikiFolder,
  wiki,
  WikiError,
  type WikiEntry,
  type WikiListing,
} from "./api";
import { readRevision } from "./knowledge";
import { treeRows } from "./tree";
import { scopedAncestors, withinScope, type WikiScope } from "./scope";
import { baseName, parentPath, parseAgentEmailPath, wikiAgentEmailRoute } from "./paths";
import { EmptyCard, WikiScopeContext } from "./shared";
import FileExplorer from "./FileExplorer";
import EditorPane from "./EditorPane";
import UploadPane from "./UploadPane";
import SearchPane from "./SearchPane";
import HistoryPane from "./HistoryPane";
import { useWorkspacePeopleDirectory } from "../mentions/useWorkspacePeople";
import TrashPane from "./TrashPane";
import { ManagedFilePane } from "./ManagedFileViews";
import WikiHome from "./WikiHome";
import AgentEmailPane from "./AgentEmailPane";
import { BrowsePane, ManagedLibraryPane, type WikiOpen as Open, type WikiOpenError as OpenError } from "./WikiBrowsePane";
export { BlobPane } from "./WikiBlobPane";
import "./wiki.css";

/**
 * The wiki screen (CAD-581): the folder tree on the left, one pane on the
 * right — a rendered page, a folder, a blob preview, the editor, the
 * upload queue, search, or a page's history. The route decides the pane
 * and the path; every pane navigates by real hrefs, so refresh and
 * back/forward work.
 */

export type WikiRoute = Extract<Route, { screen: "wiki" }>;

export interface WikiProps {
  route: WikiRoute;
  /** The href of any route, scope and drawer carried along (App's `hrefFor`). */
  navHref: (route: Route) => string;
  /** Writes are blocked (read-only board or unsigned) — the reason is shown. */
  readOnly: boolean;
  /** Why writes are blocked, when the board knows (App's `writeBlock`). */
  readOnlyReason?: string | null;
  /** The acting agent, for the "you" marker and write attribution. */
  actor: string;
  onToast: (kind: "ok" | "err" | "warn", text: string) => void;
  scope?: WikiScope;
  /** A hosted Worker board (undefined until the board's meta is known): uploads go through POST /api/wiki/upload instead of transfer jobs. */
  hosted?: boolean;
  /** The signed-in member's subject id, so hosted "edited by" can say "you". */
  viewerSub?: string | null;
  /** The proven operator (`true`), a proven non-operator (`false`) or
   *  unknown (`null`/absent). Trash discovery is operator-only; `false`
   *  never probes it and never guesses a host capability. */
  operator?: boolean | null;
  managedFiles?: boolean;
  agentEmail?: boolean;
  onManagedChange?: () => void;
  wikiDiscovery?: boolean;
  onWikiSearch?: (trigger: HTMLElement) => void;
}

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function unavailableRevision(error: unknown): boolean {
  return error instanceof WikiError && (
    error.status === 404 ||
    (error.status === 400 && (error.code === "invalid_request" || error.message.startsWith("wiki revision unavailable:")))
  );
}

export default function Wiki({ route, navHref, readOnly, readOnlyReason, actor, onToast, scope, hosted, viewerSub, operator, managedFiles, agentEmail, onManagedChange, wikiDiscovery, onWikiSearch }: WikiProps) {
  const t = useTranslate();
  const root = scope?.root ?? "";
  const { people } = useWorkspacePeopleDirectory(hosted === true && operator === true, viewerSub);
  const current = route.path ?? root;
  const validPath = withinScope(current, root);
  const emails = agentEmail && !scope ? wikiAgentEmailRoute(route) : null;
  const mailAgentId = emails?.agentId;
  const trashMode = route.mode === "trash";
  // Trash is the workspace's, not a project context's, and only a proven
  // operator gets the entry. A proven non-operator gets no discovery at all.
  const trashHref = operator === true && !scope
    ? navHref({ screen: "wiki", mode: "trash", path: null, query: null })
    : null;
  const restricted = !!managedFiles && !!route.protectedFiles && !scope;
  const home = !!wikiDiscovery && !scope && route.mode === "browse" && !route.path &&
    route.file === undefined && !route.archived && !route.protectedFiles && route.at === undefined;
  const fileHref = (target: Route) => navHref(
    restricted && target.screen === "wiki"
      ? { ...target, protectedFiles: true, archived: route.archived }
      : target,
  );
  const [children, setChildren] = useState<Record<string, WikiEntry[]>>({});
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set([""]));
  const [dirError, setDirError] = useState<Record<string, string>>({});
  const [opened, setOpen] = useState<{ at?: string; value: Open } | null>(null);
  const open = opened && opened.value.path === current && opened.at === route.at ? opened.value : null;
  const [failure, setOpenError] = useState<{ path: string; at?: string; value: OpenError } | null>(null);
  const openError = failure && failure.path === current && failure.at === route.at ? failure.value : null;
  const [tick, setTick] = useState(0);
  const [missingRoot, setMissingRoot] = useState(false);
  const chooseStartPage = useRef(Boolean(scope && current === root && route.mode === "browse"));
  const pane = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!chooseStartPage.current || !children[root]) return;
    chooseStartPage.current = false;
    const start = children[root].find((entry) => entry.kind === "page" && entry.name.toLowerCase() === "readme.md");
    if (start) navigate(navHref({ screen: "wiki", mode: "browse", path: start.path, query: null }), { replace: true });
  }, [children, root, navHref]);

  const refresh = useCallback(() => setTick((n) => n + 1), []);
  const fail = useCallback(
    (error: unknown, verb: string) => onToast("err", `${verb} failed — ${message(error)}`),
    [onToast],
  );

  const loadDir = useCallback(async (path: string) => {
    if (!withinScope(path, root)) return;
    try {
      const listing = await wiki.ls(path);
      if (path === root) setMissingRoot(false);
      const entries = listing.kind && listing.kind !== "dir"
        ? []
        : (listing.entries ?? []).filter((entry) => withinScope(entry.path, root));
      setChildren((c) => ({ ...c, [path]: entries }));
      setDirError((e) => {
        if (!(path in e)) return e;
        const next = { ...e };
        delete next[path];
        return next;
      });
    } catch (error) {
      if (scope && path === root && isMissingWikiFolder(error, path)) {
        setMissingRoot(true);
        setChildren((c) => ({ ...c, [root]: [] }));
      } else {
        setDirError((e) => ({ ...e, [path]: message(error) }));
      }
    }
  }, [root, scope]);

  // The route's path is expanded in the tree, and every folder on the way
  // is loaded — a pasted deep link opens with its branch already open.
  useEffect(() => {
    if (!validPath) return;
    const folder = mailAgentId ? `agents/${mailAgentId}` : current === root ? root : parentPath(current);
    const dirs = scopedAncestors(folder, root);
    setExpanded((prev) => {
      const next = new Set(prev);
      for (const dir of dirs) next.add(dir);
      return next;
    });
    for (const dir of dirs) void loadDir(dir);
  }, [current, root, validPath, route.mode, loadDir, tick, mailAgentId]);

  // The listings as a ref: the browse effect reads the known entry without
  // re-running every time a folder finishes loading (which would loop).
  const childrenRef = useRef(children);
  childrenRef.current = children;
  const entryOf = useCallback((path: string): WikiEntry | null => {
    for (const entries of Object.values(childrenRef.current)) {
      const hit = entries.find((entry) => entry.path === path);
      if (hit) return hit;
    }
    return null;
  }, []);

  // Open the route's path: a folder lists, a page renders, a blob previews.
  // The kind is known when the click came from a listing; a deep link asks
  // the listing route first and falls back to the file route.
  useEffect(() => {
    if (route.mode !== "browse" || !validPath || mailAgentId) return;
    const path = current;
    let cancelled = false;
    setOpenError(null);
    setOpen(null);
    const land = (next: Open) => {
      if (cancelled) return;
      setOpen({ at: route.at, value: next });
      if (next.kind === "dir") setChildren((c) => ({ ...c, [path]: next.listing.entries ?? [] }));
    };
    // A blob previews from its listing entry — the file route streams the
    // bytes, so asking it for JSON would be the wrong call. A page's text
    // comes from the file route.
    const openEntry = async (entry: WikiEntry): Promise<Open> =>
      entry.kind === "page"
        ? { path, kind: "file", page: await wiki.file(path) }
        : { path, kind: "file", page: blobPage(entry) };
    const listing = async (): Promise<Open> => {
      let ls: WikiListing;
      try {
        ls = await wiki.ls(path);
      } catch (error) {
        if (scope && path === root && isMissingWikiFolder(error, path)) {
          setMissingRoot(true);
          return { path, kind: "dir", listing: { path, entries: [] } };
        }
        throw error;
      }
      if (ls.kind && ls.kind !== "dir") {
        return openEntry(
          ls.entries?.find((e) => e.path === path) ?? {
            path,
            name: baseName(path),
            kind: ls.kind,
            size: ls.size,
            mime: ls.mime,
            rev: ls.rev,
            edited_by: ls.edited_by,
            mtime: ls.mtime,
            status: ls.status,
            status_reason: ls.status_reason,
          },
        );
      }
      return { path, kind: "dir", listing: { ...ls, path, entries: (ls.entries ?? []).filter((entry) => withinScope(entry.path, root)) } };
    };
    void (async () => {
      try {
        if (route.at !== undefined) {
          if (!path || !route.at) throw new WikiError("This revision is unavailable", 404);
          const pinned = await readRevision(path, route.at);
          // The board says whether the selector is the page's current content
          // (a hosted pinned read answers `historical: false` for it). Absent —
          // the native daemon — the view stays pinned, which is what `at` asked
          // for.
          land({ path, kind: "file", page: { ...pinned, historical: pinned.historical !== false } });
          return;
        }
        const known = path ? entryOf(path) : null;
        if (path === root || known?.kind === "dir") {
          land(await listing());
        } else if (known) {
          land(await openEntry(known));
        } else {
          try {
            land(await listing());
          } catch (error) {
            if (error instanceof WikiError && error.status === 403) throw error;
            // A pasted blob URL needs its listing metadata; the file
            // endpoint streams bytes and cannot be decoded as JSON.
            const siblings = await wiki.ls(parentPath(path));
            const entry = siblings.entries?.find((item) => item.path === path);
            land(entry && entry.kind !== "dir"
              ? await openEntry(entry)
              : { path, kind: "file", page: await wiki.file(path) });
          }
        }
      } catch (error) {
        if (cancelled) return;
        setOpenError({
          path,
          at: route.at,
          value: {
            status: error instanceof WikiError ? error.status : 0,
            message: message(error),
            // Only a definitive revision refusal suppresses retry; transient
            // service or network failures must remain retryable at the same pin.
            ...(route.at !== undefined && unavailableRevision(error) ? { at: route.at } : {}),
          },
        });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [route.mode, route.at, current, root, validPath, entryOf, tick, scope, mailAgentId]);

  const toggle = (path: string) => {
    if (expanded.has(path)) {
      setExpanded((prev) => {
        const next = new Set(prev);
        next.delete(path);
        return next;
      });
      return;
    }
    setExpanded((prev) => new Set(prev).add(path));
    if (!children[path]) void loadDir(path);
  };

  const rows = useMemo(
    () => treeRows(children, expanded, { root, self: actor }),
    [children, expanded, root, actor],
  );
  const hrefFor = (path: string) =>
    navHref({ screen: "wiki", mode: "browse", path: path || null, query: null });
  const dir = open?.kind === "dir" ? open.path : parentPath(current);

  if (!validPath) return <EmptyCard title={t("Page outside this project")}>{t("Choose a page from this project’s file explorer.")}</EmptyCard>;

  return (
    <WikiScopeContext value={scope}>
    <div className="wk-content">
      <div className="wk-split">
        <FileExplorer
          label={scope ? t("Project files") : t("Files")}
          mobileLabel={home ? t("Browse files") : undefined}
          rows={rows}
          current={current}
          folder={open?.kind === "file" ? parentPath(current) : undefined}
          emptyText={dirError[root] ? t("Files unavailable") : missingRoot || open?.kind === "dir" ? t("No pages yet") : t("Loading…")}
          hrefFor={hrefFor}
          onToggle={toggle}
          trash={trashHref ? { href: trashHref, active: trashMode } : undefined}
        />

        <div className="wk-pane" data-mode={route.mode} ref={pane} tabIndex={-1}>
          {managedFiles && route.file !== undefined ? (
            route.file && route.version
              ? <ManagedFilePane key={`${route.file}:${route.version}`} id={route.file} version={route.version} readOnly={readOnly} navHref={fileHref} onChange={onManagedChange} />
              : <PageState title={t("This file version is unavailable")}>{t("A valid file and version are required.")}</PageState>
          ) : restricted || (managedFiles && route.archived) ? (
            <ManagedLibraryPane key={`${restricted}:${!!route.archived}`} root={root} restricted={restricted} archived={!!route.archived} navHref={navHref} fileHref={fileHref} />
          ) : route.mode === "trash" ? (
            <TrashPane
              operator={operator}
              navHref={navHref}
              readOnly={readOnly}
              readOnlyReason={readOnlyReason}
              onToast={onToast}
              onRefresh={refresh}
            />
          ) : route.mode === "search" ? (
            <SearchPane route={route} navHref={navHref} managedFiles={managedFiles} />
          ) : emails ? (
            <AgentEmailPane key={current} path={current} agentId={emails.agentId} date={emails.date} navHref={navHref} />
          ) : route.mode === "history" && route.path ? (
            <HistoryPane
              path={route.path}
              navHref={navHref}
              hosted={hosted}
              viewerSub={viewerSub}
            />
          ) : route.mode === "edit" && route.path ? (
            <EditorPane
              key={route.path}
              path={route.path}
              navHref={navHref}
              readOnly={readOnly}
              onToast={onToast}
              onSaved={() => {
                refresh();
                onToast("ok", `saved ${baseName(route.path ?? "")}`);
              }}
            />
          ) : route.mode === "upload" ? (
            <UploadPane
              dir={route.path ?? dir}
              navHref={navHref}
              readOnly={readOnly}
              readOnlyReason={readOnlyReason}
              onToast={onToast}
              onUploaded={refresh}
              multipart={hosted === true}
            />
          ) : home ? (
            <WikiHome navHref={navHref} managedFiles={managedFiles} trashHref={trashHref} onWikiSearch={onWikiSearch} />
          ) : (
            <BrowsePane
              paneRef={pane}
              scope={scope}
              missingRoot={missingRoot}
              open={open}
              error={openError}
              path={current}
              at={route.at}
              dir={dir}
              navHref={navHref}
              readOnly={readOnly}
              readOnlyReason={readOnlyReason}
              hosted={hosted}
              viewerSub={viewerSub}
              accessOwner={hosted === true && operator === true}
              people={people}
              trashHref={trashHref}
              section={route.section}
              page={route.page}
              managedFiles={managedFiles}
              emailsHref={agentEmail && !scope && parseAgentEmailPath(`${current}/emails`)
                ? hrefFor(`${current}/emails`)
                : undefined}
              onToast={onToast}
              onRefresh={refresh}
              onRetryOpen={() => {
                pane.current?.focus({ preventScroll: true });
                refresh();
              }}
              onFail={fail}
            />
          )}
        </div>
      </div>
    </div>
    </WikiScopeContext>
  );
}
