import type { ResourceState } from "../../lib/cache";
import { useLocale } from "../../lib/locale";
import { resources } from "../../lib/resources";
import type { AppRow } from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import PageState from "../../ui/PageState";
import { ResourceGate } from "../../ui/ResourceStatus";
import { IconApps, IconLock } from "../../ui/icons";
import { UNVERIFIED_APPS_COPY } from "../explorer/appErrors";
import { AppGlyph } from "../explorer/shared";
import type { HomeNeed } from "../home/needs";
import {
  catalogUpdateHref,
  type CatalogUpdateHint,
  type HomeInstallation,
  type Installation,
} from "../workspace-apps/workspaceApps";
import { AppCard, homeAppTitle } from "./AppCards";

type LocalizedAppCopy = { title: string; tagline: string };

export function AppsBareState({
  loadError,
  isOp,
  onRetry,
  onAddPrivate,
}: {
  loadError: string | null;
  isOp: boolean;
  onRetry: () => void;
  onAddPrivate: () => void;
}) {
  const { t } = useLocale();
  return (
    <PageState
      title={
        loadError === UNVERIFIED_APPS_COPY
          ? t("Sign in to view your apps")
          : loadError !== null
            ? t("Apps could not be loaded")
            : t("No apps installed yet")
      }
      icon={loadError === UNVERIFIED_APPS_COPY ? <IconLock size={32} /> : <IconApps size={32} />}
      actions={
        loadError !== null && loadError !== UNVERIFIED_APPS_COPY ? (
          <Button onClick={onRetry}>{t("Retry")}</Button>
        ) : (
          <>
            <Button className="btn-primary" href="/apps/explore">{t("Explore apps")}</Button>
            {isOp && loadError === null && <Button onClick={onAddPrivate}>{t("Add private app")}</Button>}
          </>
        )
      }
    >
      {loadError === UNVERIFIED_APPS_COPY
        ? `${t(loadError)} ${t("Use Sign in in the status bar.")}`
        : loadError !== null
          ? t(loadError)
          : isOp
            ? t("Apps add new skills to your workspace — a customer list, social posts and more. Browse what's available and install one in a tap.")
            : t("Your admin hasn't installed any apps yet. Browse what's available and ask for one.")}
    </PageState>
  );
}

export function AppsAttentionBanner({
  attention,
  isOp,
  localizedById,
  updatesByInstallId,
  effectiveAttentionState,
  openHref,
}: {
  attention: HomeInstallation[];
  isOp: boolean;
  localizedById: Map<string, LocalizedAppCopy>;
  updatesByInstallId: Map<string, CatalogUpdateHint>;
  effectiveAttentionState: (h: HomeInstallation) => string;
  openHref: (installation: HomeInstallation) => string | null;
}) {
  const { locale, t } = useLocale();
  const attentionRow = (h: HomeInstallation) => {
    const s = effectiveAttentionState(h);
    const update = s === "update" ? updatesByInstallId.get(h.install_id) ?? null : null;
    const label = t(s === "off" ? "Access off" : s === "setup" ? "Finish setup" : s === "update" ? "Update ready" : "Needs attention");
    const title = localizedById.get(h.install_id)?.title ?? homeAppTitle(h, locale, t);
    const actionHref =
      s === "update" && update
        ? catalogUpdateHref(update.catalogId, h.install_id)
        : (s === "off" || s === "update" ? `/apps/manage/${h.install_id}` : openHref(h)) ?? `/apps/manage/${h.install_id}`;
    return (
      <div key={h.install_id} className="attn-row">
        <AppGlyph name={h.name} icon={h.icon} title={title} size="sm" />
        <span className="txt">
          <b>{title}</b> · {h.attention.message ? t(h.attention.message) : update ? `${t("Update available")} (v${update.latestVersion})` : label}
        </span>
        {isOp ? (
          <Button className="btn-sm" href={actionHref}>
            {t(s === "off" ? "Manage access" : s === "update" ? "Review update" : "Finish setup")}
          </Button>
        ) : (
          <span className="hint">{t("An admin needs to handle this")}</span>
        )}
      </div>
    );
  };
  return (
    <section className="attn" aria-label={t("Needs attention")}>
      <div className="attn-head"><span aria-hidden>⚠</span>{attention.length} {t(attention.length === 1 ? "app needs attention" : "apps need attention")}</div>
      {attention.map(attentionRow)}
    </section>
  );
}

export function AppsFavoritesDock({
  favorites,
  favoritesLoaded,
  favoritesLoadFailed,
  localizedById,
  openHref,
  onOpen,
  onWarm,
  onPin,
}: {
  favorites: HomeInstallation[];
  favoritesLoaded: boolean;
  favoritesLoadFailed: boolean;
  localizedById: Map<string, LocalizedAppCopy>;
  openHref: (installation: HomeInstallation) => string | null;
  onOpen: (installId: string) => void;
  onWarm: (installId: string, href: string) => void;
  onPin: (installId: string) => void;
}) {
  const { locale, t } = useLocale();
  return (
    <section className="sec apps-fav-sec" aria-label={t("Favorites")}>
      <div className="apps-kicker-row">
        <h2 className="apps-kicker">{t("Favorites")}</h2>
        {favorites.length > 0 && <span className="apps-count-pill num">{favorites.length}</span>}
      </div>
      {favorites.length > 0 ? (
        <div className="apps-pinned-dock">
          {favorites.map((h) => {
            const localized = localizedById.get(h.install_id);
            const title = localized?.title ?? homeAppTitle(h, locale, t);
            const openUrl = openHref(h);
            return (
              <div key={h.install_id} className="apps-pinned-chip">
                {openUrl === null ? (
                  <span className="apps-pinned-open" aria-label={`${t("Open")} ${title}`}>
                    <AppGlyph name={h.name} icon={h.icon} title={title} size="sm" />
                    <span className="apps-pinned-name">{title}</span>
                  </span>
                ) : (
                  <Link
                    href={openUrl}
                    className="apps-pinned-open"
                    onClick={() => onOpen(h.install_id)}
                    onMouseEnter={() => onWarm(h.install_id, openUrl)}
                    onFocus={() => onWarm(h.install_id, openUrl)}
                    aria-label={`${t("Open")} ${title}`}
                  >
                    <AppGlyph name={h.name} icon={h.icon} title={title} size="sm" />
                    <span className="apps-pinned-name">{title}</span>
                  </Link>
                )}
                <button
                  type="button"
                  className="apps-pinned-star"
                  aria-label={`${t("Unpin")} ${title}`}
                  title={t("Unpin")}
                  onClick={() => onPin(h.install_id)}
                >
                  ★
                </button>
              </div>
            );
          })}
        </div>
      ) : !favoritesLoaded ? (
        <p className="hint">{t(favoritesLoadFailed ? "Favorites could not be loaded." : "Loading favorites…")}</p>
      ) : (
        <p className="apps-fav-inline-hint">
          <span aria-hidden>★</span>
          <span>{t("Pin any app with ★ to keep everyday tools here.")}</span>
        </p>
      )}
    </section>
  );
}

export function AppsRemovedSection({
  removedList,
  localizedById,
  busy,
  unresolved,
  onRestore,
}: {
  removedList: HomeInstallation[];
  localizedById: Map<string, LocalizedAppCopy>;
  busy: string | null;
  unresolved: string | null;
  onRestore: (installId: string) => void;
}) {
  const { locale, t } = useLocale();
  return (
    <section className="sec" aria-label={t("Recently removed")}>
      <div className="apps-kicker-row">
        <h2 className="apps-kicker">{t("Recently removed")}</h2>
        <span className="apps-count-pill num">{removedList.length}</span>
      </div>
      <p className="hint mb-2">{t("Removed apps restore for 30 days, then they're deleted for good.")}</p>
      <div className="card p-0 divide-y divide-ink-800">
        {removedList.map((h) => {
          const title = localizedById.get(h.install_id)?.title ?? homeAppTitle(h, locale, t);
          return (
            <div key={h.install_id} className="rrow flex items-center gap-3 p-3">
              <AppGlyph name={h.name} icon={h.icon} title={title} size="sm" />
              <div className="grow">
                <b>{title}</b>
                <small className="block text-ink-500">
                  {t(h.attention.action === "restore" ? "Removed" : "Removed · restore window closed")}
                </small>
              </div>
              {h.attention.action === "restore" && (
                <Button className="btn-sm" disabled={busy !== null || unresolved !== null} onClick={() => onRestore(h.install_id)}>
                  {t(busy === h.install_id ? "Restoring…" : "Restore")}
                </Button>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}

export function AppsProjectAppsSection({
  projectApps,
  projectRows,
  installs,
  needs,
}: {
  projectApps: ResourceState<AppRow[]>;
  projectRows: AppRow[];
  installs: Installation[] | null;
  needs: HomeNeed[];
}) {
  const { t } = useLocale();
  return (
    <section className="sec" aria-label={t("Project apps")}>
      <div className="apps-kicker-row">
        <h2 className="apps-kicker">{t("Project apps")}</h2>
        {projectApps.data && <span className="apps-count-pill num">{projectRows.length}</span>}
      </div>
      <ResourceGate
        state={projectApps}
        loading={t("loading apps…")}
        failed={t("could not load apps")}
        onRetry={() => void resources.apps.invalidate()}
      />
      {projectApps.data && projectRows.length === 0 && (
        <div className="apps-substate text-label text-ink-500">
          <p>{t("No project apps installed")}.</p>
          <details className="apps-substate-install">
            <summary>{t("Install a project app")}</summary>
            <code className="num text-ink-300">
              cadence app install &lt;path|git-url&gt; --project &lt;key&gt;
            </code>
          </details>
        </div>
      )}
      <ul className="space-y-2.5">
        {projectRows.map((row, i) => (
          <AppCard key={`${row.project}/${row.name ?? i}`} row={row} installs={installs} needs={needs} />
        ))}
      </ul>
    </section>
  );
}
