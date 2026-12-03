import { useLocale, useTranslate } from "../../lib/locale";
import type { Route } from "../../lib/router";
import { searchShortcutHint } from "../../ui/HeaderSearch";
import Link from "../../ui/Link";
import { IconSearch } from "../../ui/icons";
import { useWikiDiscovery, discoveryRoute } from "./discovery";
import { managedRoute, useManagedFiles } from "./ManagedFileViews";
import { parentPath } from "./paths";
import { KindIcon } from "./shared";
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
  const root = { screen: "wiki", mode: "browse", path: null, query: null } as const;
  return (
    <section className="wk-home" aria-labelledby="wk-home-title">
      <header className="wk-home-head">
        <h1 id="wk-home-title" className="wk-title">{t("Wiki")}</h1>
        {(managedFiles || trashHref) && <details className="wk-home-library" onKeyDown={(event) => {
          if (event.key !== "Escape" || !event.currentTarget.open) return;
          event.preventDefault();
          event.currentTarget.open = false;
          event.currentTarget.querySelector("summary")?.focus();
        }}>
          <summary>{t("Library")}</summary>
          <nav aria-label={t("Library")}>
            {managedFiles && <Link href={navHref({ ...root, archived: true })}>{t("Archived")}</Link>}
            {managedFiles && <Link href={navHref({ ...root, protectedFiles: true })}>{t("Restricted files")}</Link>}
            {trashHref && <Link href={trashHref}>{t("Trash")}</Link>}
          </nav>
        </details>}
      </header>
      <button className="wk-home-search" type="button" onClick={(event) => onWikiSearch?.(event.currentTarget)}>
        <IconSearch size={18} /><span>{t("Search wiki")}</span><kbd aria-hidden="true">{searchShortcutHint()}</kbd>
      </button>
      <section className="wk-home-section" aria-labelledby="wk-home-recent">
        <h2 id="wk-home-recent">{t("Recently updated")}</h2>
        {state.status === "loading" ? <p role="status">{t("Loading recent pages…")}</p>
          : state.status === "error" ? <p role="alert">{t("Could not load recent pages.")} <button type="button" className="lnk" onClick={retry}>{t("Retry")}</button></p>
          : state.rows.length === 0 ? <p>{t("No recently updated pages.")}</p>
          : <ul className="wk-home-records">{state.rows.map((row) => row.kind === "page" && <li key={row.path}>
            <Link href={navHref(discoveryRoute(row))}><KindIcon kind="page" /><span className="wk-home-record-title">{row.title}</span><span className="wk-home-record-path">{parentPath(row.path) || "/"}</span><time dateTime={row.updated_at} title={row.updated_at}>{formatRelativeTime(row.updated_at)}</time></Link>
          </li>)}</ul>}
      </section>
      {managedFiles && <section className="wk-home-section" aria-labelledby="wk-home-files">
        <h2 id="wk-home-files">{t("Workspace files")}</h2>
        {files.error ? <p role="alert">{files.error}</p> : !files.rows ? <p role="status">{t("Loading files…")}</p> : files.rows.length === 0 ? <p>{t("No workspace files.")}</p> :
          <ul className="wk-home-records">{files.rows.map((row) => <li key={`${row.file.id}:${row.file.version}`}><Link href={navHref(managedRoute(row))}><KindIcon kind="file" /><span className="wk-home-record-title">{row.file.title}</span><span className="wk-home-record-path">{t("Version")} {row.file.version}</span></Link></li>)}</ul>}
      </section>}
    </section>
  );
}
