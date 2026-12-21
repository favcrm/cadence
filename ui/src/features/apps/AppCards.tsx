import { canOpenInstall } from "../explorer/installAccess";
import { resources } from "../../lib/resources";
import { useLocale, useTranslate } from "../../lib/locale";
import {
  localizedAppCategory,
  localizedAppTagline,
  localizedAppTitle,
  parseAppDisplayI18n,
  type TranslateFn,
} from "../workspace-apps/appLocale";
import {
  catalogUpdateHref,
  type CatalogUpdateHint,
  type HomeInstallation,
  type Installation,
} from "../workspace-apps/workspaceApps";
import { useQuery } from "../../lib/useResource";
import type { AppRow } from "../../lib/types";
import type { HomeNeed } from "../home/needs";
import { appApprovalChip, appHref, appPurpose, runsSummary, screenInstallHref } from "./appViewModel";
import { AppTile } from "./AppTile";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import { AppGlyph } from "../explorer/shared";
import { IconSettings } from "../../ui/icons";

export function homeAppTitle(h: HomeInstallation, locale: string, t: TranslateFn): string {
  return localizedAppTitle(
    { title: h.title, i18n: parseAppDisplayI18n(h.i18n, { wire: true }), listing: h.listing },
    locale,
    t,
  );
}

export function homeAppTagline(h: HomeInstallation, locale: string, t: TranslateFn): string {
  return localizedAppTagline(
    { tagline: h.tagline, i18n: parseAppDisplayI18n(h.i18n, { wire: true }), listing: h.listing },
    locale,
    t,
  );
}

/**
 * One installed app's launcher tile: bespoke SVG icon, title, real summary,
 * and version/status footer. Uses a stretched main link so the footer update
 * version link (`→ vX.Y.Z`), pin button, and Settings gear stay clickable without nested links.
 */
export function InstalledCard({
  h,
  updateHint,
  layout,
  pinned,
  canPin,
  localized,
  href,
  settingsHref,
  onPin,
  onOpen,
  warm,
}: {
  h: HomeInstallation;
  updateHint: CatalogUpdateHint | null;
  layout: "grid" | "list";
  pinned: boolean;
  canPin: boolean;
  localized?: { title: string; tagline: string };
  href: string | null;
  settingsHref: string | null;
  onPin: () => void;
  onOpen: () => void;
  warm: (installId: string, href: string) => void;
}) {
  const { locale, t } = useLocale();
  const state = h.attention.state;
  const catalogUpdate = state === "ok" ? updateHint : null;
  const effectiveState = catalogUpdate ? "update" : state;
  const statusKey =
    effectiveState === "off" ? "Access off"
    : effectiveState === "setup" ? "Finish setup"
    : effectiveState === "update" ? "Update ready"
    : effectiveState === "attention" ? "Needs attention"
    : "Installed";
  const tone = effectiveState === "update" ? "info" : effectiveState === "setup" || effectiveState === "attention" ? "warn" : "";
  const listing = h.listing;
  const category = listing?.category;
  const title = localized?.title ?? homeAppTitle(h, locale, t);
  const summary = localized?.tagline ?? homeAppTagline(h, locale, t);
  const publisher = listing?.publisher?.name;
  return (
    <AppTile
      name={h.name}
      icon={h.icon}
      title={title}
      summary={summary}
      category={category ? localizedAppCategory(category, locale) : undefined}
      meta={<>
        {publisher && <span className="card-publisher">{publisher}</span>}
        {h.project && <span className="card-publisher">{t("Project")}: {h.project}</span>}
      </>}
      version={h.version ? `v${h.version}` : t("Installed")}
      status={t(statusKey)}
      statusId={`app-card-status-${h.install_id}`}
      statusAction={catalogUpdate ? <Link id={`app-card-status-${h.install_id}`} className="app-update-link num" href={catalogUpdateHref(catalogUpdate.catalogId, h.install_id)} aria-label={`${t("Review update")} — ${title} (v${catalogUpdate.latestVersion})`} title={t("Review update")}>→ v{catalogUpdate.latestVersion}</Link> : undefined}
      tone={tone}
      href={href}
      note={t("No unique app page — see Manage")}
      onOpen={onOpen}
      onPrefetch={href === null ? undefined : () => warm(h.install_id, href)}
      pinned={pinned}
      compact={layout === "list"}
      actions={<>
        <button
          type="button"
          className={`app-card-action-btn ${pinned ? "is-pinned" : ""}`}
          disabled={!canPin}
          aria-pressed={pinned}
          aria-label={`${t(pinned ? "Unpin" : "Pin")} ${title}`}
          title={t(pinned ? "Unpin" : "Pin")}
          onClick={onPin}
        >
          {pinned ? "★" : "☆"}
        </button>
        {settingsHref !== null && (
          <Link
            className="app-card-settings"
            href={settingsHref}
            aria-label={`${t("Settings")} — ${title}`}
            title={t("Settings")}
          >
            <IconSettings size={14} />
          </Link>
        )}
      </>}
    />
  );
}

export function AppCard({
  row,
  installs,
  needs,
}: {
  row: AppRow;
  installs: Installation[] | null;
  needs: HomeNeed[];
}) {
  const t = useTranslate();
  const approval = appApprovalChip(row, t);
  const title = row.title?.trim() || row.name || t("App");
  const appName = row.name;
  const legacyHref = appName ? appHref(row.project, appName) : null;
  const screenHref = appName ? screenInstallHref(installs, row.project, appName) : null;
  const sameName = appName ? (installs ?? []).filter((i) => i.name === appName) : [];
  const blocked = sameName.length > 0 && sameName.every((i) => !canOpenInstall(i.state, i.removed));
  const href = blocked ? null : (screenHref ?? legacyHref);
  return (
    <li className="card px-3.5 py-3 min-w-0" data-app={row.name ?? undefined}>
      <div className="app-card-layout">
        <AppGlyph name={appName ?? title} title={title} size="sm" />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2 min-w-0">
            {href ? (
              <Link href={href} className="min-w-0 break-words hover:text-accent">
                <span className="text-cardtitle font-medium text-ink-100">{title}</span>
              </Link>
            ) : (
              <span className="text-cardtitle font-medium text-ink-100">{title}</span>
            )}
            <span className={`chip shrink-0 ${approval.cls}`}>{approval.text}</span>
          </div>
          {row.project && (
            <p className="text-micro text-ink-500 mt-0.5 break-words">{t("Project")}: {row.project}</p>
          )}
          <p className="text-label text-ink-400 mt-0.5 break-words">{appPurpose(row)}</p>
          <p className="text-micro text-ink-500 mt-1" data-summary>
            {row.error ? (
              row.error
            ) : row.project && appName ? (
              <AppActivity project={row.project} name={appName} needs={needs} />
            ) : (
              t("activity unavailable")
            )}
          </p>
        </div>
        {href && <Button href={href} className="app-card-action" aria-label={`${t("Open")} ${title} ${t("in")} ${row.project}`}>{t("Open app")}</Button>}
        {screenHref && legacyHref && <Link href={legacyHref} className="text-micro text-ink-500 hover:text-accent">{t("Legacy page")}</Link>}
      </div>
    </li>
  );
}

export function AppActivity({
  project,
  name,
  needs,
}: {
  project: string;
  name: string;
  needs: HomeNeed[];
}) {
  const t = useTranslate();
  const runs = useQuery(resources.appRuns(`${project}/${name}`));
  if (runs.status === "failed") return <>{t("activity unavailable")}</>;
  if (!runs.data) return <>{t("reading activity…")}</>;
  return <>{runsSummary(runs.data, needs, t) ?? t("Nothing running yet")}</>;
}
