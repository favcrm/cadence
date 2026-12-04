import { useRef } from "react";
import { useLocale, useTranslate } from "../../lib/locale";
import type { Route } from "../../lib/router";
import { searchShortcutHint } from "../../ui/HeaderSearch";
import Link from "../../ui/Link";
import { IconCaret, IconChevron, IconDocuments, IconSearch } from "../../ui/icons";
import { useWikiDiscovery, discoveryRoute } from "./discovery";
import { managedRoute, useManagedFiles } from "./ManagedFileViews";
import { parentPath } from "./paths";
import { KindIcon } from "./shared";
import { WikiListSkeleton } from "./WikiLoading";
import "./wiki-home.css";

export default function WikiHome({ navHref, managedFiles, trashHref, onWikiSearch }: {
  navHref: (route: Route) => string;
  managedFiles?: boolean;
  trashHref: string | null;
  onWikiSearch?: (trigger: HTMLElement) => void;
}) {
  const t = useTranslate();
  const { formatRelativeTime } = useLocale();
  const { state, retry } = useWikiDiscovery("", true);
  const files = useManagedFiles({ path: "" }, !!managedFiles);
  const recentHeading = useRef<HTMLHeadingElement>(null);
  const recentLoading = state.status === "loading";
  const filesLoading = !files.rows && !files.error;
  const root = { screen: "wiki", mode: "browse", path: null, query: null } as const;
  return (
    <section className="wk-home" aria-labelledby="wk-home-title">
      <header className="wk-home-head">
        <div className="wk-home-heading">
          <h1 id="wk-home-title" className="wk-title">{t("Wiki")}</h1>
          <p>{t("Project notes, team playbooks, and shared files.")}</p>
        </div>
        {(managedFiles || trashHref) && <details className="wk-home-library" onKeyDown={(event) => {
          if (event.key !== "Escape" || !event.currentTarget.open) return;
          event.preventDefault();
          event.currentTarget.open = false;
          event.currentTarget.querySelector("summary")?.focus();
        }}>
          <summary className="btn"><IconDocuments />{t("Library")}<IconChevron /></summary>
          <nav aria-label={t("Library")}>
            {managedFiles && <Link href={navHref({ ...root, archived: true })}>{t("Archived")}</Link>}
            {managedFiles && <Link href={navHref({ ...root, protectedFiles: true })}>{t("Restricted files")}</Link>}
            {trashHref && <Link href={trashHref}>{t("Trash")}</Link>}
          </nav>
        </details>}
      </header>
      <button className="wk-home-search" type="button" aria-haspopup="dialog" onClick={(event) => onWikiSearch?.(event.currentTarget)}>
        <IconSearch size={16} />
        <strong>{t("Search wiki")}</strong>
        <span className="wk-home-search-hint" aria-hidden="true">{t("Find a page or file by title")}</span>
        <kbd aria-hidden="true">{searchShortcutHint()}</kbd>
      </button>
      <div className="wk-home-sections">
        <section className="wk-home-section" aria-labelledby="wk-home-recent">
          <div className="wk-home-section-head">
            <h2 id="wk-home-recent" ref={recentHeading} tabIndex={-1}>{t("Recently updated")}</h2><span className="slabel" aria-hidden="true">{t("Updated")}</span>
          </div>
          <p className="sr-only" role="status">{recentLoading ? t("Loading recent pages…") : null}</p>
          <div aria-busy={recentLoading}>
            {recentLoading ? <WikiListSkeleton variant="recent" />
              : state.status === "error" ? <p role="alert">{t("Could not load recent pages.")} <button type="button" className="lnk" onClick={() => {
                recentHeading.current?.focus({ preventScroll: true });
                retry();
              }}>{t("Retry")}</button></p>
              : state.rows.length === 0 ? <p>{t("No recently updated pages.")}</p>
              : <ul className="wk-home-records">{state.rows.map((row) => row.kind === "page" && <li key={row.path}>
                <Link href={navHref(discoveryRoute(row))}>
                  <span className="wk-home-record-icon"><KindIcon kind="page" /></span>
                  <span className="wk-home-record-label">
                    <span className="wk-home-record-title">{row.title}</span>
                    <span className="wk-home-record-path">{parentPath(row.path) || "/"}</span>
                  </span>
                  <time className="wk-home-record-meta num" dateTime={row.updated_at} title={row.updated_at}>{formatRelativeTime(row.updated_at)}</time>
                  <IconCaret className="wk-home-record-arrow" size={12} />
                </Link>
              </li>)}</ul>}
          </div>
        </section>
        {managedFiles && <section className="wk-home-section" aria-labelledby="wk-home-files">
          <div className="wk-home-section-head">
            <h2 id="wk-home-files">{t("Workspace files")}</h2><span className="slabel" aria-hidden="true">{t("Version")}</span>
          </div>
          <p className="sr-only" role="status">{filesLoading ? t("Loading files…") : null}</p>
          <div aria-busy={filesLoading}>
            {files.error ? <p role="alert">{files.error}</p> : !files.rows ? <WikiListSkeleton variant="workspace" /> : files.rows.length === 0 ? <p>{t("No workspace files.")}</p> :
              <ul className="wk-home-records">{files.rows.map((row) => <li key={`${row.file.id}:${row.file.version}`}>
                <Link href={navHref(managedRoute(row))}>
                  <span className="wk-home-record-icon"><KindIcon kind="file" /></span>
                  <span className="wk-home-record-title">{row.file.title}</span>
                  <span className="wk-home-record-meta wk-home-record-version num">
                    <span className="sr-only">{t("Version")} </span><span aria-hidden="true">v</span>{row.file.version}
                  </span>
                  <IconCaret className="wk-home-record-arrow" size={12} />
                </Link>
              </li>)}</ul>}
          </div>
        </section>}
      </div>
    </section>
  );
}
