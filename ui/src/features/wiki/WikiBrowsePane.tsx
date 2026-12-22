import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { Route } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused } from "../../lib/privateSession";
import Button from "../../ui/Button";
import PageState from "../../ui/PageState";
import { IconTrash, IconWarning } from "../../ui/icons";
import { wiki, type WikiListing, type WikiPage } from "./api";
import { isCollectionRoot } from "./knowledge";
import CollectionPane from "./CollectionPane";
import { withinScope, type WikiScope } from "./scope";
import { baseName, joinPath } from "./paths";
import { previewKind } from "./preview";
import {
  WikiToolbar,
  Crumbs,
  EmptyCard,
  Failure,
  Loading,
  LockIcon,
  Note,
  WIKI_ROOT_LABEL,
} from "./shared";
import PagePane from "./PagePane";
import FolderPane, { type DeleteReceipt } from "./FolderPane";
import type { HumanPerson } from "../threads/humanThreadsClient";
import WikiAccessPanel from "./WikiAccessPanel";
import { ManagedList } from "./ManagedFileViews";
import { WikiFileHeaderSkeleton, WikiFileLoadingStage } from "./WikiLoading";
import { BlobPane } from "./WikiBlobPane";

export type WikiOpen =
  | { path: string; kind: "dir"; listing: WikiListing }
  | { path: string; kind: "file"; page: WikiPage };

export type WikiOpenError = { status: number; message: string; at?: string };

const ROOT_CRUMB_LINK = ".wk-crumbs > a:first-child";

export function ManagedLibraryPane({ root, restricted, archived, navHref, fileHref }: {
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

export function BrowsePane({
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
  open: WikiOpen | null;
  error: WikiOpenError | null;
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

function Bar({ path, navHref }: { path: string; navHref: (route: Route) => string }) {
  return (
    <WikiToolbar path={path} navHref={navHref} />
  );
}
