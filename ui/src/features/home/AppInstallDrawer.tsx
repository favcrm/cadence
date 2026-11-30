import { useEffect, useMemo, useState } from "react";
import { useLocale } from "../../lib/locale";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { installationAppHref } from "../apps/appViewModel";
import { canOpenInstall } from "../explorer/installAccess";
import {
  loadPublicApp,
  loadPublicVersions,
  selectedRelease,
  useBoardInstalls,
  type PublicApp,
  type PublicVersions,
} from "../explorer/publicDirectory";
import ReleasePanel from "../explorer/releasePanel";
import type { Viewer } from "../projects/work";
import {
  localizedAppCategory,
  localizedAppSummary,
  localizedAppTagline,
  localizedAppTitle,
  pickLocaleEntry,
} from "../workspace-apps/appLocale";
import type { Installation } from "../workspace-apps/workspaceApps";

/**
 * CAD-2939: in-chat owner-consent app install drawer opened from `AppInstallCard`.
 * Reuses the exact published catalogue lookup (`loadPublicApp` / `loadPublicVersions`)
 * and `ReleasePanel` (`check -> review -> confirm -> apply` with digest pinning and
 * uncertain-write locks) without navigating away from Home chat.
 */
export default function AppInstallDrawer({
  appKey,
  appLabel,
  isOwner,
  onInstalled,
  onClose,
}: {
  appKey: string;
  appLabel: string;
  isOwner: boolean;
  onInstalled: (row: Installation) => void;
  onClose: () => void;
}) {
  const { locale, t } = useLocale();
  const [app, setApp] = useState<PublicApp | null | undefined>(undefined);
  const [appError, setAppError] = useState<string | null>(null);
  const [appTick, setAppTick] = useState(0);
  const [versions, setVersions] = useState<PublicVersions | null>(null);
  const [versionsError, setVersionsError] = useState<string | null>(null);
  const [versionsTick, setVersionsTick] = useState(0);
  const [selectedVersion, setSelectedVersion] = useState<string | null>(null);

  const viewer = useMemo<Viewer>(
    () => ({ operator: isOwner, readOnly: !isOwner }),
    [isOwner],
  );
  const installs = useBoardInstalls(viewer);

  useEffect(() => {
    setApp(undefined);
    setAppError(null);
    setVersions(null);
    setVersionsError(null);
    setSelectedVersion(null);
  }, [appKey]);

  useEffect(() => {
    const controller = new AbortController();
    loadPublicApp(appKey, controller.signal)
      .then((row) => {
        if (controller.signal.aborted) return;
        setAppError(null);
        setApp(row);
      })
      .catch((e: unknown) => {
        if (controller.signal.aborted) return;
        setAppError(e instanceof Error ? e.message : "Could not load the app.");
      });
    return () => controller.abort();
  }, [appKey, appTick]);

  useEffect(() => {
    if (!app) return;
    setVersions(null);
    setVersionsError(null);
    const controller = new AbortController();
    loadPublicVersions(app, controller.signal)
      .then((doc) => {
        if (!controller.signal.aborted) setVersions(doc);
      })
      .catch((e: unknown) => {
        if (!controller.signal.aborted) {
          setVersionsError(
            e instanceof Error ? e.message : "The published versions didn't load.",
          );
        }
      });
    return () => controller.abort();
  }, [app, versionsTick]);

  const matching = useMemo(() => {
    if (!app) return [];
    return (installs.rows ?? []).filter(
      (row) => row.name === app.app || row.catalogue?.id === app.id,
    );
  }, [app, installs.rows]);

  const install = matching.length === 1 ? matching[0] : null;
  const chooser = matching.length > 1 ? matching : null;
  const openHref =
    install && canOpenInstall(install.state, install.removed)
      ? installationAppHref(
          installs.rows?.filter((row) => row.state !== "removed"),
          install.install_id,
        )
      : null;

  const { release } = selectedRelease(versions, selectedVersion);
  const catalogHref = `/apps/catalog/${encodeURIComponent(appKey)}`;

  const locListing = app ? pickLocaleEntry(app.listing.i18n, locale) : undefined;
  const displayTitle = app
    ? localizedAppTitle({ title: app.title, i18n: app.i18n, listing: app.listing }, locale, t)
    : appLabel;
  const displaySummary = app
    ? localizedAppSummary({ summary: app.summary, i18n: app.i18n, listing: app.listing }, locale, t)
    : "";
  const displayIntro = app
    ? localizedAppTagline(
        { tagline: app.listing.tagline, i18n: app.i18n, listing: app.listing },
        locale,
        t,
      ) || displaySummary
    : undefined;
  const displayDescription = app
    ? locListing?.about ?? app.listing.description ?? displaySummary
    : "";
  const highlights = app ? locListing?.can ?? app.listing.highlights ?? [] : [];
  const category = app?.listing.category
    ? localizedAppCategory(app.listing.category, locale)
    : undefined;

  return (
    <DrawerShell
      kind="app-install"
      label={`${t("Hosted App")}: ${displayTitle}`}
      kicker={category ? `${t("Hosted App")} · ${category}` : t("Hosted App")}
      title={displayTitle}
      subtitle={displayIntro}
      scrim="board"
      size="md"
      modal
      trapFocus
      portal
      dataAttributes={{
        "data-app-install-drawer": appKey,
      }}
      onClose={onClose}
      secondary={
        <Link className="btn btn-sm btn-ghost" href={catalogHref} onClick={onClose}>
          {t("Open full catalog page")}
        </Link>
      }
    >
      <div className="space-y-4">
        {app === undefined && appError === null && (
          <p className="text-label text-ink-400" role="status">
            {t("Loading…")}
          </p>
        )}

        {appError !== null && (
          <div className="card px-4 py-4 space-y-2" role="alert">
            <p className="text-label text-ink-200">{t(appError)}</p>
            <Button size="sm" onClick={() => setAppTick((n) => n + 1)}>
              {t("Retry")}
            </Button>
          </div>
        )}

        {app === null && appError === null && (
          <div className="card px-4 py-4 space-y-3" role="status" data-app-install-not-found={appKey}>
            <p className="text-label text-ink-200">
              {t("This app is not available in the Apps catalog.")}
            </p>
            <Link className="btn btn-sm btn-ghost" href="/apps/explore" onClick={onClose}>
              {t("Browse Apps")}
            </Link>
          </div>
        )}

        {app && (
          <>
            <ReleasePanel
              app={app}
              release={release}
              versions={versions}
              versionsError={versionsError}
              onRetryVersions={() => setVersionsTick((n) => n + 1)}
              install={install}
              installsReady={installs.rows !== null && !installs.loading}
              installsError={installs.error}
              onRetryInstalls={installs.retry}
              refreshInstalls={installs.refresh}
              onApplied={(row) => {
                installs.accept(row);
                onInstalled(row);
              }}
              openHref={openHref}
              operator={isOwner}
              signedIn={true}
              chooser={chooser}
              installParamMissing={false}
              onSelectVersion={(version) => setSelectedVersion(version)}
            />

            {displayDescription && (
              <section className="space-y-1.5">
                <h3 className="text-label font-medium text-ink-200">{t("About this app")}</h3>
                <p className="text-label text-ink-400 break-words">{displayDescription}</p>
              </section>
            )}

            {highlights.length > 0 && (
              <section className="space-y-1.5">
                <h3 className="text-label font-medium text-ink-200">{t("What you can do")}</h3>
                <ul className="list-disc pl-5 space-y-1 text-label text-ink-400">
                  {highlights.slice(0, 5).map((item, idx) => (
                    <li key={`${idx}:${item}`}>{item}</li>
                  ))}
                </ul>
              </section>
            )}

            {app.listing.stores && app.listing.stores.length > 0 && (
              <section className="space-y-1.5">
                <h3 className="text-label font-medium text-ink-200">{t("Your data")}</h3>
                <ul className="list-disc pl-5 space-y-1 text-label text-ink-400">
                  {app.listing.stores.map((item) => (
                    <li key={item}>{item}</li>
                  ))}
                  {app.listing.personalData && (
                    <li className="font-medium text-ink-300">{t("Contains personal data.")}</li>
                  )}
                </ul>
              </section>
            )}
          </>
        )}
      </div>
    </DrawerShell>
  );
}
