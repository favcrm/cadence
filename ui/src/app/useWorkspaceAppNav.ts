import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ActiveInstallation } from "../features/app-shell/AppShell";
import {
  buildAppNav,
  readLastApp,
  sectionFromSearch,
  writeLastApp,
  type AppNav,
  type LastApp,
  type VerifiedApp,
} from "../features/app-shell/appNav";
import { noteAppScreen } from "../features/app-shell/sidebarPrefs";
import { useWhatsAppUnread } from "../features/app-shell/whatsappUnread";
import { installationAppHref } from "../features/apps/appViewModel";
import { appLoadErrorCopy } from "../features/explorer/appErrors";
import { contextNavigationSearch } from "../features/projects/contextRoute";
import { parseAppDisplayI18n } from "../features/workspace-apps/appLocale";
import { parseNavigation } from "../features/workspace-apps/screen/screenLifecycle";
import { useInstallations } from "../features/workspace-apps/useInstallations";
import { APPS_CHANGED_EVENT } from "../features/workspace-apps/workspaceApps";
import { useLocale } from "../lib/locale";
import {
  goTo,
  locationHref,
  stripAppRouteParams,
  type AppLocation,
  type Route,
} from "../lib/router";
import type { Meta } from "../lib/types";
import { navigationSearch, primaryScreenLaunch, setMountedAppSectionQueries, warmAppShell } from "./lazyRoutes";

export interface UseWorkspaceAppNavOptions {
  meta: Meta;
  loc: AppLocation;
  route: Route;
  href: string;
  search: string;
  hostedBoard: boolean;
  boardReadOnly: boolean;
}

/** Manages installed-app verification, app-screen section queries, and sidebar Apps menu state. */
export function useWorkspaceAppNav({
  meta,
  loc,
  route,
  href,
  search,
  hostedBoard,
  boardReadOnly,
}: UseWorkspaceAppNavOptions) {
  const { locale, t } = useLocale();
  const [activeApp, setActiveApp] = useState<ActiveInstallation | null>(null);
  const onAppScreen = route.screen === "workspaceApp" || route.screen === "workspaceAppKey";
  // Fetch the route chunk while the installed-app index is being verified.
  useEffect(() => {
    if (onAppScreen) warmAppShell();
  }, [onAppScreen]);

  // Board-level Apps menu (CAD-784, CAD-1116): the installed apps come
  // from the verified installation list (or the shell's receipt for the
  // open one), never from the bare route, so a forged installId in the
  // URL produces no entry. The active or last-used app also lists its
  // sections, and that stays on every screen.
  const reportInstallation = useCallback((info: ActiveInstallation | null) => {
    setActiveApp((prev) => {
      if (prev === null && info === null) return prev;
      if (
        prev !== null && info !== null &&
        prev.installId === info.installId && prev.kind === info.kind && prev.title === info.title &&
        JSON.stringify(prev.navigation) === JSON.stringify(info.navigation) &&
        JSON.stringify(prev.i18n) === JSON.stringify(info.i18n)
      ) {
        return prev;
      }
      return info;
    });
  }, []);

  // Loading, error and ready stay separate: a failed refresh keeps the last
  // good list and says so; a busy daemon is retried before it does.
  // Only the operator may read the list; member and agent sessions would get a
  // 403 and a permanent notice, so they do not ask. CAD-1537: a signed-in
  // viewer of a `--read-only` board reads it as the operator's session does.
  const screenReader = meta?.operator === false && meta.signed_in === true &&
    (meta.session?.user?.role === "member" || boardReadOnly);
  const [appsTick, setAppsTick] = useState(0);
  useEffect(() => {
    const bump = () => setAppsTick((n) => n + 1);
    window.addEventListener(APPS_CHANGED_EVENT, bump);
    return () => window.removeEventListener(APPS_CHANGED_EVENT, bump);
  }, []);
  const listReader = meta?.operator === true || screenReader;
  // CAD-1537: a member resolves app keys from `/api/app-home`, never the
  // operator-only installed-app list.
  const memberHome = screenReader && !boardReadOnly;
  const onAppsBrowserRoute = route.screen === "apps" || route.screen === "appsExplore";
  const wasOnAppsBrowserRef = useRef(onAppsBrowserRoute);
  const [appsVisitTick, setAppsVisitTick] = useState(0);
  useEffect(() => {
    const entering = onAppsBrowserRoute && !wasOnAppsBrowserRef.current;
    wasOnAppsBrowserRef.current = onAppsBrowserRoute;
    if (entering) setAppsVisitTick((n) => n + 1);
  }, [onAppsBrowserRoute]);
  const installationsRefreshKey = `${appsVisitTick}:${appsTick}`;
  const installations = useInstallations(listReader, installationsRefreshKey, memberHome ? "home" : "list", meta?.operator === true);
  const screenLaunchScope = hostedBoard && meta.screen_launch_scope === true;
  const warmAppOnIntent = (installId: string, targetHref: string): boolean => {
    if (!screenLaunchScope || targetHref.includes("?")) return false;
    const installation = installations.list?.find((entry) => entry.install_id === installId);
    if (!installation || !primaryScreenLaunch(installation)) return false;
    // Intent can warm static code, never mint a document or action capability.
    warmAppShell();
    return true;
  };

  // A removed or disabled app is not an app to open: drop it from the menu.
  // It stays visible on the Apps surface, which is where it is managed.
  const installed: VerifiedApp[] = useMemo(
    () => (installations.list ?? [])
      .filter((i) => i.removed == null && (i.state ?? "active") === "active")
      .map((i) => ({
        installId: i.install_id,
        kind: i.name,
        title: i.title || i.name,
        navigation: parseNavigation(i.navigation),
        i18n: parseAppDisplayI18n(i.i18n, { wire: true }),
        listing: i.listing ?? null,
      })),
    [installations.list],
  );
  const keyInstallations = route.screen === "workspaceAppKey"
    ? (installations.list ?? []).filter((installation) =>
        installation.name === route.appKey &&
        installation.removed == null &&
        (installation.state ?? "active") === "active",
      )
    : [];
  let routeInstallId: string | null = null;
  if (route.screen === "workspaceApp") routeInstallId = route.installId;
  else if (route.screen === "workspaceAppKey" && installations.error === null && keyInstallations.length === 1) {
    routeInstallId = keyInstallations[0].install_id;
  }
  // CAD-1438: resolve an install id to its canonical `/apps/<key>` path
  // against the operator-verified list only — a removed install, an
  // unknown id or a shared key answers null (retired), never a guess.
  const resolveAppPath = useCallback(
    (installId: string) => installationAppHref(installations.list, installId),
    [installations.list],
  );
  const [appBreadcrumbTarget, setAppBreadcrumbTarget] = useState<HTMLSpanElement | null>(null);
  const [appActionsTarget, setAppActionsTarget] = useState<HTMLDivElement | null>(null);
  const receipt = onAppScreen && activeApp !== null && activeApp.installId === routeInstallId ? activeApp : null;
  const menuApps = receipt === null ? installed
    : installed.some((a) => a.installId === receipt.installId)
      ? installed.map((app) => app.installId === receipt.installId
          ? {
              ...app,
              navigation: receipt.navigation ?? app.navigation,
              i18n: receipt.i18n ?? app.i18n,
            }
          : app)
      : [...installed, receipt];
  const activeId = onAppScreen && routeInstallId !== null
    ? menuApps.find((a) => a.installId === routeInstallId)?.installId ?? null
    : null;

  const [last, setLast] = useState<LastApp | null>(() => readLastApp());
  const selectedMenuApp = menuApps.find((app) => app.installId === activeId);
  const rememberedSectionQuery = onAppScreen && last?.sectionQuery && (
    (route.screen === "workspaceApp" && last.installId === route.installId) ||
    (route.screen === "workspaceAppKey" && last.appKey === route.appKey)
  ) ? last.sectionQuery : null;
  const keyMatchedSectionQuery = route.screen === "workspaceAppKey"
    ? installed.find((app) => app.kind === route.appKey)?.navigation?.section_query ?? null
    : null;
  const currentSectionQuery = onAppScreen
    ? (selectedMenuApp?.navigation?.section_query ??
        receipt?.navigation?.section_query ??
        keyMatchedSectionQuery ??
        rememberedSectionQuery)
    : null;
  const activeSectionQueries = useMemo(() => {
    if (!onAppScreen) return [];
    const set = new Set<string>();
    if (currentSectionQuery) set.add(currentSectionQuery);
    for (const app of menuApps) {
      if (app.navigation?.section_query) set.add(app.navigation.section_query);
    }
    return Array.from(set);
  }, [onAppScreen, currentSectionQuery, menuApps]);
  useEffect(() => {
    setMountedAppSectionQueries(activeSectionQueries);
    return () => {
      setMountedAppSectionQueries([]);
    };
  }, [activeSectionQueries]);

  const activeAppKey = selectedMenuApp?.kind ?? receipt?.kind ?? (route.screen === "workspaceAppKey" ? route.appKey : null);
  const activeDeclaredSectionQuery = selectedMenuApp?.navigation?.section_query ?? receipt?.navigation?.section_query ?? null;
  const activeSection = selectedMenuApp ? sectionFromSearch(search, selectedMenuApp.navigation) : null;
  useEffect(() => {
    if (activeId === null) return;
    setLast((prev) => {
      if (
        prev !== null &&
        prev.installId === activeId &&
        prev.section === activeSection &&
        (prev.appKey ?? null) === activeAppKey &&
        (prev.sectionQuery ?? null) === activeDeclaredSectionQuery
      ) {
        return prev;
      }
      const next: LastApp = {
        installId: activeId,
        section: activeSection,
        ...(activeAppKey ? { appKey: activeAppKey } : {}),
        ...(activeDeclaredSectionQuery ? { sectionQuery: activeDeclaredSectionQuery } : {}),
      };
      writeLastApp(next);
      return next;
    });
  }, [activeId, activeSection, activeAppKey, activeDeclaredSectionQuery]);
  // CAD-1692: the sidebar unfolds Apps on entering an app, judged from the route.
  useEffect(() => { noteAppScreen(onAppScreen, activeId); }, [onAppScreen, activeId]);

  const whatsappUnread = useWhatsAppUnread();
  const hiddenAppSections = useCallback(
    (app: VerifiedApp): ReadonlySet<string> | null => {
      if (app.kind !== "waba") return null;
      // Templates & Broadcasts are Official API only; hide when unconfigured, loading, or Linked.
      const provider = whatsappUnread.get(app.installId)?.provider ?? null;
      return provider === "official" ? null : new Set(["templates", "broadcasts"]);
    },
    [whatsappUnread],
  );
  const appMenu: AppNav = {
    ...buildAppNav({
      apps: menuApps,
      onAppScreen,
      activeId,
      activeHref: href,
      last,
      hiddenSections: hiddenAppSections,
      locale,
      t,
      installHref: (installId) => {
        // CAD-1438: app menu entries emit only the canonical key route.
        // A receipt-only app (in the menu but not the list) or a shared
        // key cannot spell one — the entry falls back to the inert
        // current href rather than the retired installation-ID route.
        const href2 = resolveAppPath(installId);
        if (href2 === null) return href;
        // `installationAppHref` returns the encoded path; the route stores
        // the decoded key, and valid keys carry no encodable characters.
        const next: Route = { screen: "workspaceAppKey", appKey: decodeURIComponent(href2.slice("/apps/".length)) };
        if (installId === activeId) {
          return locationHref(goTo(loc, next), contextNavigationSearch(route, next, search), next);
        }
        const targetSectionQuery = menuApps.find((app) => app.installId === installId)?.navigation?.section_query ?? null;
        return locationHref(
          goTo(loc, next),
          stripAppRouteParams(navigationSearch(route, next, search, activeSectionQueries), targetSectionQuery),
          route,
        );
      },
    }),
    notice: installations.retrying
      ? { text: "The workspace is busy. Retrying the app list…", retrying: true, onRetry: installations.retry }
      : installations.error !== null
        ? { text: appLoadErrorCopy(installations.error, "Your apps didn't load."), retrying: false, onRetry: installations.retry }
        : null,
  };

  return {
    onAppScreen,
    waitForApp: onAppScreen && activeApp === null,
    onAppsBrowserRoute,
    reportInstallation,
    screenReader,
    listReader,
    memberHome,
    installations,
    screenLaunchScope,
    warmAppOnIntent,
    installed,
    resolveAppPath,
    appBreadcrumbTarget,
    setAppBreadcrumbTarget,
    appActionsTarget,
    setAppActionsTarget,
    activeSectionQueries,
    appMenu,
  };
}
