import { useEffect } from "react";
import type { ActiveInstallation, AppShellHeaderTargets } from "../features/app-shell/AppShell";
import { Notice } from "../features/app-shell/shared/States";
import { installationAppHref } from "../features/apps/appViewModel";
import { wakingBanner } from "../features/auth/access";
import { appLoadErrorCopy } from "../features/explorer/appErrors";
import type { Viewer } from "../features/projects/work";
import { ScreenLaunchRoute } from "../features/workspace-apps/screen/ScreenLaunchRoute";
import type { InstallationsState } from "../features/workspace-apps/useInstallations";
import { useLocale } from "../lib/locale";
import type { Route } from "../lib/router";
import { navigate } from "../lib/useLocation";
import Link from "../ui/Link";
import RouteErrorBoundary from "../ui/RouteErrorBoundary";
import { ScreenLoading } from "../ui/ScreenLoading";
import { AppShell, primaryScreenLaunch, reloadWithDraft, WorkspaceApp } from "./lazyRoutes";

export function WorkspaceAppEntry({
  route,
  search,
  installations,
  viewer,
  listReader,
  recheckFinished,
  onRetryWorkspace,
  onInstallation,
  header,
  onBack,
  automaticUpdatesEnabled,
  screenLaunchScope,
}: {
  route: Extract<Route, { screen: "workspaceApp" | "workspaceAppKey" }>;
  /** The current query — the `install` pin is read from it. */
  search: string;
  installations: InstallationsState;
  viewer: Viewer;
  /** CAD-1537: this viewer may resolve an installed app (the operator, a
   *  signed-in `--read-only` board viewer, or a member via app-home). */
  listReader: boolean;
  recheckFinished: boolean;
  onRetryWorkspace: () => void;
  onInstallation: (installation: ActiveInstallation | null) => void;
  header: AppShellHeaderTargets;
  onBack: () => void;
  automaticUpdatesEnabled: boolean;
  screenLaunchScope: boolean;
}) {
  const { t } = useLocale();
  if (viewer.operator === null) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        {wakingBanner(viewer) ? (
          <Notice state="access-unavailable">
            <span role="status">{t("Workspace waking or unreachable.")} {recheckFinished ? t("Retry when ready.") : t("Checking again for up to 60 seconds…")}</span>
            {recheckFinished && <button type="button" className="lnk ml-2" onClick={onRetryWorkspace}>{t("Retry workspace")}</button>}
          </Notice>
        ) : <ScreenLoading label={t("Checking access…")} />}
      </main>
    );
  }
  if (!listReader) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t(route.screen === "workspaceApp" ? "App link unavailable" : "App unavailable")}</h1>
        <p className="text-body text-ink-400 mt-2">{t("Sign in as the operator to resolve an installed app.")}</p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  if (installations.error !== null) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("Couldn’t load installed apps")}</h1>
        <p className="text-body text-ink-400 mt-2" role="alert">
          {t(appLoadErrorCopy(installations.error, "The installed-app list is unavailable."))}
        </p>
        <button type="button" className="lnk mt-3" onClick={installations.retry}>{t("Retry")}</button>
      </main>
    );
  }
  if (installations.list === null) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <ScreenLoading label={t("Loading installed apps…")} />
      </main>
    );
  }

  const legacyId = route.screen === "workspaceApp" ? route.installId : null;
  const canonicalPath = legacyId === null ? null : installationAppHref(installations.list, legacyId);
  if (legacyId !== null && canonicalPath === null) {
    const known = installations.list.some((installation) => installation.install_id === legacyId);
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App link retired")}</h1>
        <p className="text-body text-ink-400 mt-2">
          {known
            ? t("This installation’s old link cannot name it anymore — open it from your apps.")
            : t("This link does not name an installed app anymore — it may have been removed.")}
        </p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  const matches = installations.list.filter(
    (installation) => installation.removed == null && (route.screen === "workspaceAppKey"
      ? installation.name === route.appKey
      : installation.install_id === route.installId),
  );
  const appKey = route.screen === "workspaceAppKey" ? route.appKey : matches[0].name;
  if (matches.length === 0) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App not installed")}</h1>
        <p className="text-body text-ink-400 mt-2">{t("No active installation with app key “{appKey}” was found.").replace("{appKey}", () => appKey)}</p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  if (matches.length > 1) {
    // CAD-1438: an ambiguous key cannot spell a canonical URL and the
    // retired ID route must not resolve it either — say so, with the
    // installations named for the operator, but no dead-end links.
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App key is ambiguous")}</h1>
        <p className="text-body text-ink-400 mt-2">
          {t("More than one active installation uses app key “{appKey}”, so this route cannot pick one. Remove or rename the duplicates and the link works again.").replace("{appKey}", () => appKey)}
        </p>
        <ul className="mt-4 space-y-1 text-body text-ink-400">
          {matches.map((installation) => (
            <li key={installation.install_id}>
              {installation.title || installation.name} · {installation.project_link || "workspace"}
            </li>
          ))}
        </ul>
        <p className="mt-3"><Link href="/apps" className="lnk">{t("All apps")}</Link></p>
      </main>
    );
  }

  const installation = matches[0];
  // A pin only refuses a different installation; it never selects one or
  // grants access. Check it before either redirecting or mounting the app.
  const pinnedInstall = new URLSearchParams(search).get("install");
  if (pinnedInstall !== null && pinnedInstall !== installation.install_id) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App link retired")}</h1>
        <p className="text-body text-ink-400 mt-2">
          {t("This link was made for a different installation of “{appKey}” — its context cannot be carried to the current one.").replace("{appKey}", () => appKey)}
        </p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  if (legacyId !== null && canonicalPath !== null) {
    // Keep the original query bytes; add only the missing immutable pin.
    const pinnedSearch = pinnedInstall === null
      ? `${search}${search ? "&" : "?"}install=${encodeURIComponent(legacyId)}`
      : search;
    return <LegacyAppRedirect href={canonicalPath + pinnedSearch + location.hash} />;
  }
  const launchTag = screenLaunchScope && !search ? primaryScreenLaunch(installation) : null;
  const screenLaunch = launchTag ? { tag: launchTag, appName: installation.name } : undefined;
  return (
    <RouteErrorBoundary resetKey={`${installation.install_id}:${appKey}:${search}`} onReload={reloadWithDraft}>
    <ScreenLaunchRoute
      installId={installation.install_id}
      hint={screenLaunch}
      viewer={viewer}
      fallback={<div className="px-4 lg:px-8 py-6"><ScreenLoading label={t("Loading apps…")} /></div>}
    >
    {(takeRouteScreenLaunch) => (
    <AppShell
      key={installation.install_id}
      installId={installation.install_id}
      initialTitle={installation.title || installation.name}
      screenLaunch={screenLaunch}
      takeRouteScreenLaunch={takeRouteScreenLaunch}
      viewer={viewer}
      onInstallation={onInstallation}
      header={header}
    >
      {(onMediaAttach, contextId, screen) => (
        <WorkspaceApp
          installId={installation.install_id}
          appKey={appKey}
          viewer={viewer}
          onBack={onBack}
          contextId={contextId}
          onMediaAttach={onMediaAttach}
          onScreenDrawer={screen.onScreenDrawer}
          onRoute={screen.onRoute}
          presentation={screen.presentation}
          onScreenClosed={screen.onScreenClosed}
          drawerTarget={screen.drawerTarget}
          restoreDrawer={screen.restoreDrawer}
          onRestoreDrawerConsumed={screen.onRestoreDrawerConsumed}
          automaticUpdatesEnabled={automaticUpdatesEnabled}
          initialScope={screen.initialScope}
          onScreenState={screen.onScreenState}
          suppressLoadingOverlay={screen.suppressLoadingOverlay}
        />
      )}
    </AppShell>
    )}
    </ScreenLaunchRoute>
    </RouteErrorBoundary>
  );
}

/** Compatibility changes the URL only; all entry guards live above it. */
export function LegacyAppRedirect({ href }: { href: string }) {
  const { t } = useLocale();
  useEffect(() => {
    navigate(href, { replace: true });
  }, [href]);
  return (
    <main className="px-4 lg:px-8 pt-10 pb-9">
      <p className="text-body text-ink-400" role="status">{t("Opening the app…")}</p>
    </main>
  );
}
