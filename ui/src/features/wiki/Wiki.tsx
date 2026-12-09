import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { fmtBytes } from "../../lib/fmt";
import type { Route } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import Button from "../../ui/Button";
import PageState from "../../ui/PageState";
import { IconTrash, IconWarning } from "../../ui/icons";
import {
  blobPage,
  isMissingWikiFolder,
  wiki,
  WikiError,
  type WikiEntry,
  type WikiExtractedResponse,
  type WikiListing,
  type WikiPage,
} from "./api";
import WikiSourcePreview from "./WikiSourcePreview";
import { isCollectionRoot, readRevision } from "./knowledge";
import CollectionPane from "./CollectionPane";
import { treeRows } from "./tree";
import { scopedAncestors, withinScope, type WikiScope } from "./scope";
import { baseName, joinPath, parentPath, parseAgentEmailPath, wikiAgentEmailRoute } from "./paths";
import { relTime } from "./history";
import { kindLabel, previewKind, type PreviewKind } from "./preview";
import {
  WikiToolbar,
  Crumbs,
  EmptyCard,
  Failure,
  Loading,
  LockIcon,
  Note,
  WIKI_ROOT_LABEL,
  useWikiBlobSource,
  WikiScopeContext,
} from "./shared";
import FileExplorer from "./FileExplorer";
import PagePane from "./PagePane";
import WikiDocumentHeader from "./WikiDocumentHeader";
import { statusText, whoLabel } from "./hosted";
import EditorPane from "./EditorPane";
import FolderPane, { type DeleteReceipt } from "./FolderPane";
import UploadPane from "./UploadPane";
import SearchPane from "./SearchPane";
import HistoryPane from "./HistoryPane";
import { useWorkspacePeopleDirectory } from "../mentions/useWorkspacePeople";
import type { HumanPerson } from "../threads/humanThreadsClient";
import WikiAccessPanel from "./WikiAccessPanel";
import TrashPane from "./TrashPane";
import { ManagedFilePane, ManagedList } from "./ManagedFileViews";
import WikiHome from "./WikiHome";
import { WikiFileHeaderSkeleton, WikiFileLoadingStage } from "./WikiLoading";
import AgentEmailPane from "./AgentEmailPane";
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

type Open =
  | { path: string; kind: "dir"; listing: WikiListing }
  | { path: string; kind: "file"; page: WikiPage };

type OpenError = { status: number; message: string; at?: string };
const ROOT_CRUMB_LINK = ".wk-crumbs > a:first-child";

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
          trash={!home && trashHref ? { href: trashHref, active: trashMode } : undefined}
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

function ManagedLibraryPane({ root, restricted, archived, navHref, fileHref }: {
  root: string;
  restricted: boolean;
  archived: boolean;
  navHref: (route: Route) => string;
  fileHref: (route: Route) => string;
}) {
  const t = useTranslate();
  const [query, setQuery] = useState("");
  const route = { screen: "wiki", mode: "browse", path: null, query: null } as const;
  return (
    <section className="grid gap-4 p-4">
      <div className="flex flex-wrap items-center gap-2">
        <Button href={navHref(route)}>{t("Files")}</Button>
        <strong>{t(restricted ? "Restricted files" : "Archived")}</strong>
        {restricted
          ? <Button href={navHref({ ...route, protectedFiles: true, archived: !archived })}>{t(archived ? "Active" : "Archived")}</Button>
          : root === "" && <Button href={navHref({ ...route, protectedFiles: true, archived: true })}>{t("Restricted files")}</Button>}
      </div>
      {restricted && (
        <form noValidate className="wk-sinput" onSubmit={(event) => {
          event.preventDefault();
          const value = new FormData(event.currentTarget).get("q");
          setQuery(typeof value === "string" ? value.trim() : "");
        }}>
          <input className="field" type="search" name="q" maxLength={200} aria-label={t("Search restricted files")} />
          <Button type="submit">{t("Search")}</Button>
        </form>
      )}
      <ManagedList
        key={query}
        path={root}
        archived={archived}
        query={query}
        protectedFiles={restricted}
        empty={restricted ? <p className="text-secondary text-ink-400">{t("No restricted files match.")}</p> : undefined}
        navHref={fileHref}
      />
    </section>
  );
}

function BrowsePane({
  paneRef,
  scope,
  missingRoot,
  open,
  error,
  path,
  at,
  dir,
  navHref,
  readOnly,
  readOnlyReason,
  hosted,
  viewerSub,
  accessOwner,
  people,
  trashHref,
  section,
  page: citedPage,
  managedFiles,
  emailsHref,
  onToast,
  onRefresh,
  onRetryOpen,
  onFail,
}: {
  paneRef: RefObject<HTMLDivElement | null>;
  scope?: WikiScope;
  missingRoot: boolean;
  open: Open | null;
  error: OpenError | null;
  path: string;
  at?: string;
  dir: string;
  navHref: (route: Route) => string;
  readOnly: boolean;
  readOnlyReason?: string | null;
  hosted?: boolean;
  viewerSub?: string | null;
  accessOwner?: boolean;
  people?: readonly HumanPerson[];
  /** The operator's Trash screen, absent for a non-operator or a context. */
  trashHref: string | null;
  section?: string;
  page?: number;
  managedFiles?: boolean;
  emailsHref?: string;
  onToast: (kind: "ok" | "err" | "warn", text: string) => void;
  onRefresh: () => void;
  onRetryOpen: () => void;
  onFail: (error: unknown, verb: string) => void;
}) {
  const t = useTranslate();
  const [creating, setCreating] = useState<{ kind: "page" | "dir"; value: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [accessOpen, setAccessOpen] = useState(false);
  const [receipt, setReceipt] = useState<(DeleteReceipt & { folder: string }) | null>(null);
  const openingRootFocus = useRef<{ href: string; path: string; at: string | undefined } | null>(null);
  const rememberOpeningRoot = useCallback((shell: HTMLDivElement | null) => {
    if (!shell) return;
    return () => {
      const root = shell.querySelector<HTMLAnchorElement>(ROOT_CRUMB_LINK);
      if (root && shell.ownerDocument.activeElement === root) {
        openingRootFocus.current = { href: root.href, path, at };
      }
    };
  }, [path, at]);
  const opening = !open && !error;
  useLayoutEffect(() => {
    // The final toolbar depends on the admitted kind. Carry focus only for
    // this opening, and only to the same rendered navigation target.
    const focus = openingRootFocus.current;
    openingRootFocus.current = null;
    if (opening || !focus || focus.path !== path || focus.at !== at) return;
    const pane = paneRef.current;
    if (!pane || pane.ownerDocument.activeElement !== pane.ownerDocument.body) return;
    const root = pane.querySelector<HTMLAnchorElement>(ROOT_CRUMB_LINK);
    if (root?.href === focus.href) root.focus({ preventScroll: true });
  }, [opening, path, at, paneRef]);
  useEffect(() => { setReceipt(null); setAccessOpen(false); }, [path]);
  useEffect(() => onPrivateReadsPaused(() => setReceipt(null)), []);
  const createContext = async () => {
    if (!scope || readOnly) return;
    setBusy(true);
    try {
      await wiki.mkdir(scope.root);
      onRefresh();
    } catch (error) {
      onFail(error, "Create project context");
    } finally {
      setBusy(false);
    }
  };

  if (error) {
    if (error.status === 403) {
      // CAD-1312: the refusal is the pane's one calm state — same 403
      // condition and message selection, the shared PageState styling.
      return (
        <>
          <Bar path={path} navHref={navHref} />
          <PageState title={error.message.includes("session") ? t("Sign in to view these pages") : t("Access unavailable")} actions={
            <Button href={navHref({ screen: "wiki", mode: "browse", path: null, query: null })}>
              {t("Back to")} {scope?.label ?? t(WIKI_ROOT_LABEL)}
            </Button>
          }>
            {error.message.includes("session") ? t("Use Sign in at the top of the board to open your project pages.") : error.message}
          </PageState>
        </>
      );
    }
    if (error.at !== undefined) {
      // A pinned revision that is gone, was never retained, or belongs to a
      // scope this caller cannot read: the page itself is still there, so the
      // way out is the current revision, not a retry of the same selector.
      return (
        <>
          <Bar path={path} navHref={navHref} />
          <PageState title={t("This revision is unavailable")} icon={<IconWarning size={32} />} actions={
            <Button href={navHref({ screen: "wiki", mode: "browse", path, query: null })}>
              {t("Open the current revision")}
            </Button>
          }>
            {error.message}
          </PageState>
        </>
      );
    }
    return (
      <>
        <Bar path={path} navHref={navHref} />
        <Failure what="could not open this path" error={error.message} onRetry={onRetryOpen} />
      </>
    );
  }
  if (!open) {
    const root = scope?.root ?? "";
    if (path === root) return <Loading what="loading the wiki…" />;
    return <div className="wk-file-preview" ref={rememberOpeningRoot}>
      <WikiFileHeaderSkeleton breadcrumb={<Crumbs path={root} hrefFor={(target) => navHref({ screen: "wiki", mode: "browse", path: target || null, query: null })} />} />
      <WikiFileLoadingStage label="Opening…" />
    </div>;
  }

  const write = async () => {
    if (!creating) return;
    const name = creating.value.trim();
    if (!name) return;
    if (name.includes("/") || !withinScope(joinPath(dir, name), scope?.root ?? "")) {
      onToast("err", "Use a page or folder name without path separators.");
      return;
    }
    setBusy(true);
    try {
      if (creating.kind === "dir") {
        await wiki.mkdir(joinPath(dir, name));
        onToast("ok", `created ${name}/`);
      } else {
        const target = joinPath(dir, name.endsWith(".md") ? name : `${name}.md`);
        await wiki.save(target, "", "none");
        onToast("ok", `created ${baseName(target)}`);
        onRefresh();
        navigate(navHref({ screen: "wiki", mode: "edit", path: target, query: null }));
        return;
      }
      setCreating(null);
      onRefresh();
    } catch (e) {
      onFail(e, creating.kind === "dir" ? "new folder" : "new page");
    } finally {
      setBusy(false);
    }
  };

  const newRow = creating && (
    <form noValidate
      className="wk-newrow"
      onSubmit={(e) => {
        e.preventDefault();
        void write();
      }}
    >
      <input
        className="field wk-newinput"
        autoFocus
        aria-label={creating.kind === "dir" ? t("Folder name") : t("Page name")}
        placeholder={creating.kind === "dir" ? t("folder name") : t("page name")}
        value={creating.value}
        onChange={(e) => setCreating({ ...creating, value: e.target.value })}
      />
      <Button variant="primary" onClick={() => void write()} disabled={busy}>
        create
      </Button>
      <Button onClick={() => setCreating(null)}>cancel</Button>
    </form>
  );

  if (open.kind === "dir") {
    const accessButton = accessOwner && path !== "" ? (
      <Button aria-expanded={accessOpen} onClick={() => setAccessOpen((v) => !v)}>
        {t("Access")}
      </Button>
    ) : null;
    const accessPanel = accessOwner && path !== "" ? (
      <WikiAccessPanel
        path={path}
        open={accessOpen}
        onClose={() => setAccessOpen(false)}
        people={people ?? []}
        readOnly={readOnly}
        onToast={onToast}
      />
    ) : null;
    // The root is a list of folders on both boards: neither accepts a page or
    // an upload at `""` itself (the namespaces below it carry their own
    // grants), so its buttons stay off without claiming the caller is
    // read-only — a member's `users/<id>/` and `global/` are writable.
    const rootHere = path === "";
    const locked = !rootHere && (open.listing.writable === false || open.listing.locked === true);
    const writeBlocked = readOnly || locked || missingRoot || rootHere;
    return (
      <>
        <WikiToolbar path={path} navHref={navHref} actions={<>
            <Button disabled={writeBlocked} onClick={() => setCreating({ kind: "page", value: "" })}>
              {t("New page")}
            </Button>
            <Button disabled={writeBlocked} onClick={() => setCreating({ kind: "dir", value: "" })}>
              {t("New folder")}
            </Button>
            <Button
              href={navHref({ screen: "wiki", mode: "upload", path: path || null, query: null })}
              disabled={writeBlocked}
            >
              {t("Upload")}
            </Button>
            {emailsHref && <Button href={emailsHref}>{t("Emails")}</Button>}
            <Button href={navHref({ screen: "wiki", mode: "search", path: null, query: null })}>{t("Search")}</Button>
            {trashHref && <Button href={trashHref} icon={<IconTrash />}>{t("Trash")}</Button>}
            {managedFiles && <Button href={navHref({ screen: "wiki", mode: "browse", path: null, query: null, archived: true })}>{t("Archived")}</Button>}
            {managedFiles && rootHere && <Button href={navHref({ screen: "wiki", mode: "browse", path: null, query: null, protectedFiles: true })}>{t("Restricted files")}</Button>}
            {accessButton}
        </>} />
        {accessPanel}
        {missingRoot && scope && (
          <EmptyCard title={t("No project context yet")} action={
            <Button disabled={readOnly || busy} onClick={() => void createContext()}>{t("Create project context")}</Button>
          }>
            {t("Start with a project brief, research, or decisions.")}
            {readOnly && readOnlyReason && ` ${readOnlyReason}`}
          </EmptyCard>
        )}
        {locked && (
          <Note warn>
            <LockIcon size={13} />
            {path}/ {t("is read-only for you — you can read it, not write here.")}
          </Note>
        )}
        {readOnly && !locked && !missingRoot && (
          <Note warn>{readOnlyReason ?? t("Writes are disabled on this board.")}</Note>
        )}
        {newRow}
        {!missingRoot && isCollectionRoot(path) && <CollectionPane path={path} navHref={navHref} readOnly={readOnly} />}
        {!missingRoot && <FolderPane
          entries={open.listing.entries ?? []}
          managedPath={managedFiles ? path : undefined}
          receipt={receipt?.folder === path ? receipt : null}
          onReceipt={(next) => setReceipt({ ...next, folder: path })}
          navHref={navHref}
          readOnly={writeBlocked}
          trashHref={trashHref}
          onRefresh={onRefresh}
          onToast={onToast}
          onFail={onFail}
        />}
      </>
    );
  }

  const page = open.page;
  const fileAccessButton = accessOwner && page.path !== "" ? (
    <Button aria-expanded={accessOpen} onClick={() => setAccessOpen((v) => !v)}>
      {t("Access")}
    </Button>
  ) : null;
  const fileAccessPanel = accessOwner && page.path !== "" ? (
    <WikiAccessPanel
      path={page.path}
      open={accessOpen}
      onClose={() => setAccessOpen(false)}
      people={people ?? []}
      readOnly={readOnly}
      onToast={onToast}
    />
  ) : null;
  if (page.kind === "page" || page.historical) {
    return (
      <PagePane
        page={page}
        navHref={navHref}
        readOnly={readOnly || page.historical === true}
        hosted={hosted}
        viewerSub={viewerSub}
        section={section}
        citedPage={citedPage}
        accessButton={fileAccessButton}
        accessPanel={fileAccessPanel}
      />
    );
  }
  return (
    <BlobPane
      page={page}
      blob={previewKind(baseName(page.path), page.mime)}
      navHref={navHref}
      hosted={hosted}
      viewerSub={viewerSub}
      accessButton={fileAccessButton}
      accessPanel={fileAccessPanel}
    />
  );
}

export function BlobPane({ page, blob, navHref, hosted, viewerSub, accessButton, accessPanel }: {
  page: WikiPage;
  blob: PreviewKind;
  navHref: (route: Route) => string;
  hosted?: boolean;
  viewerSub?: string | null;
  accessButton?: ReactNode;
  accessPanel?: ReactNode;
}) {
  const t = useTranslate();
  const { src, download, error, loading } = useWikiBlobSource(page.path, blob, true);
  const name = baseName(page.path);
  const status = statusText(page.status);
  const supportsBotView = hosted === true || page.status != null;
  const [view, setView] = useState<"original" | "extracted">("original");
  const [extractedState, setExtractedState] = useState<{
    status: "idle" | "loading" | "ready" | "unavailable" | "error";
    data: WikiExtractedResponse | null;
    error: string | null;
  }>({ status: "idle", data: null, error: null });
  const [refreshTick, setRefreshTick] = useState(0);

  useEffect(() => {
    setView("original");
    setExtractedState({ status: "idle", data: null, error: null });
  }, [page.path, page.rev]);

  useEffect(() => {
    if (!supportsBotView || view !== "extracted") return;
    let cancelled = false;
    const generation = privateSessionGeneration();
    const stop = onPrivateReadsPaused(() => {
      cancelled = true;
      setExtractedState({ status: "idle", data: null, error: null });
    });
    setExtractedState({ status: "loading", data: null, error: null });
    wiki
      .extracted(page.path)
      .then((data) => {
        if (cancelled || generation !== privateSessionGeneration() || !privateReadsAllowed()) return;
        setExtractedState({ status: "ready", data, error: null });
      })
      .catch((err: unknown) => {
        if (cancelled || generation !== privateSessionGeneration()) return;
        if (err instanceof WikiError && (err.status === 404 || err.status === 501)) {
          setExtractedState({ status: "unavailable", data: null, error: null });
          return;
        }
        setExtractedState({
          status: "error",
          data: null,
          error: err instanceof Error ? err.message : String(err),
        });
      });
    return () => {
      cancelled = true;
      stop();
    };
  }, [page.path, page.rev, refreshTick, supportsBotView, view]);

  const effectiveStatus = extractedState.data?.status ?? page.status;
  const effectiveReason = extractedState.data?.status_reason ?? page.status_reason;
  const effectiveStatusMeta = statusText(effectiveStatus);
  const ocrWarningBanner = effectiveStatusMeta?.warn ? (
    <Note warn>
      <strong>{t("Bots cannot read text from this file yet.")}</strong>{" "}
      {t("Upload a searchable PDF or source spreadsheet/document so assistants can cite prices and terms.")}
      {effectiveReason ? <span className="num"> ({effectiveReason})</span> : null}
    </Note>
  ) : null;

  return (
    <div className="wk-file-preview">
      <WikiDocumentHeader
        breadcrumb={<Crumbs path={page.path} hrefFor={(path) => navHref({ screen: "wiki", mode: "browse", path: path || null, query: null })} />}
        title={name}
        metadata={<>
          <span className="chip bg-ink-800 text-ink-300">{kindLabel(name, page.mime)}</span>
          {page.size != null && <p className="wk-meta">{fmtBytes(page.size)}</p>}
          {page.mime && <p className="wk-meta">{page.mime}</p>}
          {page.edited_by && <p className="wk-meta">{t("uploaded by")} {whoLabel(page.edited_by, viewerSub, t, hosted)}</p>}
          {status && <p className="wk-meta">{t(status.text)}{page.status_reason ? ` — ${page.status_reason}` : ""}</p>}
          {page.mtime && <p className="wk-meta">{relTime(page.mtime)}</p>}
        </>}
        primary={download && <a className="btn btn-primary" href={download} download={name}>{t("Download")}</a>}
        secondary={<>
          <Button href={navHref({ screen: "wiki", mode: "search", path: null, query: null })}>{t("Search")}</Button>
          {accessButton}
        </>}
      />
      {accessPanel}
      {ocrWarningBanner}
      {supportsBotView && (
        <div className="wk-blob-tabs" role="tablist" aria-label={t("File inspection mode")}>
          <button
            type="button"
            role="tab"
            aria-selected={view === "original"}
            className={`wk-blob-tab${view === "original" ? " on" : ""}`}
            onClick={() => setView("original")}
          >
            {t("Original preview")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={view === "extracted"}
            className={`wk-blob-tab${view === "extracted" ? " on" : ""}`}
            onClick={() => setView("extracted")}
          >
            {t("Bot view")}
          </button>
        </div>
      )}
      {view === "extracted" && supportsBotView ? (
        extractedState.status === "loading" ? (
          <WikiFileLoadingStage label="Loading extracted text…" />
        ) : extractedState.status === "unavailable" ? (
          <Note>{t("Extracted bot view is unavailable on this board.")}</Note>
        ) : extractedState.status === "error" ? (
          <Failure what="could not load extracted text" error={extractedState.error ?? "Unknown error"} />
        ) : extractedState.data?.status === "pending" ? (
          <Note>
            {t("Text extraction is still queued. Check again in a moment.")}{" "}
            <Button onClick={() => setRefreshTick((n) => n + 1)}>{t("Refresh")}</Button>
          </Note>
        ) : extractedState.data && extractedState.data.extracted.trim() !== "" ? (
          <div className="wk-extracted-wrap">
            <div className="wk-extracted-meta">
              <span className="chip bg-ink-800 text-ink-300">
                {extractedState.data.status ?? "indexed"}
              </span>
              {extractedState.data.rev && (
                <span className="wk-meta num">
                  {t("Revision")} {extractedState.data.rev.slice(0, 12)}
                </span>
              )}
              <span className="wk-meta num">
                {extractedState.data.char_count ?? extractedState.data.extracted.length} {t("chars")}
              </span>
              <span className="wk-meta num">
                ~{extractedState.data.estimated_tokens ?? Math.ceil(extractedState.data.extracted.length / 4)} {t("tokens")}
              </span>
            </div>
            <WikiSourcePreview
              key={JSON.stringify([page.path, extractedState.data.rev ?? page.rev, "extracted"])}
              text={extractedState.data.extracted}
              format="text"
              label={t("Extracted text")}
              footLabel={t("Indexed text seen by assistants")}
            />
          </div>
        ) : (
          <Note warn>
            {t("No searchable text was extracted from this file.")}
            {effectiveReason ? ` (${effectiveReason})` : ""}
          </Note>
        )
      ) : error ? <Failure what="could not open this file" error={error} /> : loading ? <WikiFileLoadingStage label="Loading file contents…" /> : <div className="wk-pstage">
        {blob === "image" && src ? (
          <img className="wk-img" src={src} alt={name} />
        ) : blob === "video" && src ? (
          <video className="wk-video" src={src} controls preload="metadata">
            <track kind="captions" />
          </video>
        ) : blob === "pdf" && src ? (
          // Chrome's PDF viewer will not run in a fully sandboxed frame, and the sandbox stays:
          // the blob opens in its own tab, where the browser's isolated viewer renders it.
          <a className="btn btn-primary" href={src} target="_blank" rel="noopener noreferrer">{t("Open PDF")}</a>
        ) : (
          <div className="wk-no-preview">
            <strong>{t("No inline preview")}</strong>
            <p className="wk-ebody">{download
              ? t("Download the original to open it in another app.")
              : t("This file type cannot be displayed here.")}</p>
          </div>
        )}
      </div>}
    </div>
  );
}

function Bar({ path, navHref }: { path: string; navHref: (route: Route) => string }) {
  return (
    <WikiToolbar path={path} navHref={navHref} />
  );
}
