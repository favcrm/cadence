import Link from "../../ui/Link";
import Button from "../../ui/Button";
import { useLocale } from "../../lib/locale";
import { installationAppHref } from "../apps/appViewModel";
import { localizedAppTitle } from "../workspace-apps/appLocale";
import { canOpenInstall } from "./installAccess";
import { InstalledActions } from "./releasePanel";
import type { InstallRef } from "./publicDirectoryApi";
import { rowCatalogue } from "./useBoardInstalls";

/** The catalogue record a failed public lookup may still stand for: only
 * installations whose recorded `catalogue.id` names this page's id (an exact
 * `?installation=` picks inside them — never another install). It carries no
 * published metadata, so no release/version check is offered. */
export function LocalInstallPanel({ id, appError, onRetry, rows, installsError, onRetryInstalls, recordsUnreadable, installationParam, operator }: {
  id: string;
  appError: string | null;
  onRetry: () => void;
  rows: InstallRef[] | null;
  installsError: string | null;
  onRetryInstalls: () => void;
  recordsUnreadable: boolean;
  installationParam: string | null;
  operator: boolean;
}) {
  const { locale, t } = useLocale();
  const catalogued = (rows ?? []).filter((row) => {
    const claim = rowCatalogue(row);
    return claim.kind === "id" && claim.id === id;
  });
  const named = installationParam !== null ? catalogued.find((row) => row.install_id === installationParam) ?? null : null;
  const installParamMissing = installationParam !== null && rows !== null && named === null;
  // Only a claimant with a readable install_id may be chosen or linked.
  const chooser = installationParam === null && catalogued.length > 1
    ? catalogued.filter((row) => typeof row.install_id === "string")
    : null;
  const install = installationParam !== null ? named : catalogued.length === 1 ? catalogued[0] : null;
  // A claimant without a readable install_id stays a fact row — no Open,
  // Manage or chooser link can name it.
  const addressable = install !== null && typeof install.install_id === "string" ? install : null;
  const removed = addressable !== null && (addressable.state === "removed" ||
    (addressable.removed != null && addressable.removed !== 0));
  // A disabled or removed install has no openable route: offering Open there
  // sends the reader to "Unknown installation".
  const openable = addressable !== null && canOpenInstall(addressable.state, addressable.removed);
  const openHref = addressable && openable
    ? installationAppHref(rows?.filter((row) => row.state !== "removed"), addressable.install_id)
    : null;
  const titleSource = install ?? catalogued[0];
  const title = titleSource ? localizedAppTitle(titleSource, locale, t) : id;
  return (
    <article className="pub-detail" aria-label={title}>
      <p className="pub-back"><Link href="/apps/explore">{t("All published apps")}</Link></p>
      {appError !== null ? (
        <div className="err card px-4 py-3 mb-4 text-label" role="alert">
          {t(appError)} <Button onClick={onRetry}>{t("Try again")}</Button>
        </div>
      ) : (
        <p className="pub-note" role="status">{t("This app is not listed in the public directory.")}</p>
      )}
      {catalogued.length > 0 && (
        <aside className="pub-install-panel" aria-label={t("Installed app")}>
          <h2 className="pub-panel-title">{title}</h2>
          {installParamMissing && (
            <p className="pub-note" role="status">
              {t("The linked installation is not in this workspace.")}
            </p>
          )}
          {chooser && (
            <div className="pub-note" role="status">
              <p>
                {t("This app has more than one installation. Choose which one to review — none is picked for you.")}
              </p>
              <ul className="pub-chooser">
                {chooser.map((row) => (
                  <li key={row.install_id}>
                    <Link
                      replace
                      href={`/apps/catalog/${encodeURIComponent(id)}?${new URLSearchParams({ installation: row.install_id })}`}
                    >
                      {localizedAppTitle(row, locale, t)} · {row.version ?? "—"}
                      {row.project ? ` · ${row.project}` : ""}
                    </Link>
                  </li>
                ))}
              </ul>
            </div>
          )}
          {addressable && (
            <>
              <dl className="pub-facts">
                <div>
                  <dt>{t("Installed")}</dt>
                  <dd>{addressable.version ?? "—"}</dd>
                </div>
              </dl>
              {removed ? (
                <p className="pub-note" role="status">{t("This installation was removed and cannot be opened or changed here.")}</p>
              ) : (
                <div className="pub-actions">
                  <InstalledActions install={addressable} openHref={openHref} operator={operator} />
                </div>
              )}
            </>
          )}
          <p className="pub-caption">
            {t(removed ? "This removed installation is retained in the workspace." : "The installed copy stays usable. Published versions and update checks return when the catalogue answers.")}
          </p>
        </aside>
      )}
      {recordsUnreadable && (
        <p className="pub-note" role="status">
          {t("Some installed-app records could not be fully read — check again before assuming this app is absent.")}{" "}
          <Button size="sm" onClick={onRetryInstalls}>{t("Retry")}</Button>
        </p>
      )}
      {installsError && (
        <p className="pub-note" role="alert">
          {t("Installed apps could not be checked. Retry before installing.")}{" "}
          <Button size="sm" onClick={onRetryInstalls}>{t("Retry")}</Button>
        </p>
      )}
    </article>
  );
}

export function CatalogDetailSkeleton({ label }: { label: string }) {
  const { t } = useLocale();
  return <article className="pub-detail">
    <div className="pub-back"><Link href="/apps/explore">{t("All published apps")}</Link></div>
    <p className="sr-only" role="status">{label}</p>
    <div aria-hidden="true">
      <header className="pub-heading pub-skeleton-heading">
        <span className="app-skeleton" /><span className="app-skeleton" /><span className="app-skeleton" /><span className="app-skeleton" />
      </header>
      <div className="pub-layout">
        <div className="app-skeleton pub-skeleton-cover" />
        <div className="card pub-install-panel pub-skeleton-workspace">
          <span className="app-skeleton" /><span className="app-skeleton" /><span className="app-skeleton" />
        </div>
      </div>
    </div>
  </article>;
}
