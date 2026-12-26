import type { RefObject } from "react";
import SignIn from "../features/auth/SignIn";
import type { TrialBannerState } from "../features/settings/useHostedTrialStatus";
import NotificationInbox from "../features/threads/NotificationInbox";
import { humanThreadsAvailable } from "../lib/humanThreads";
import { useLocale } from "../lib/locale";
import { resources } from "../lib/resources";
import type { Route, Screen } from "../lib/router";
import type { Health, HostedLocalAssignmentTodo, Meta } from "../lib/types";
import type { AssignmentReadStatus } from "../lib/useDeferredOverview";
import { wikiAvailable } from "../lib/wikiAvailable";
import HeaderSearch, { type HeaderSearchHandle } from "../ui/HeaderSearch";
import { IconList, IconSidebarCollapse, IconSidebarExpand } from "../ui/icons";
import Link from "../ui/Link";
import LocalLanguage from "../ui/LocalLanguage";
import StatusChips from "../ui/StatusChips";
import ThemeToggle from "../ui/ThemeToggle";
import { MobileTrialPill } from "../ui/TrialStatusCard";
import { SCREEN_LABEL, settingsHomeRoute } from "./lazyRoutes";

export interface WorkspaceHeaderProps {
  meta: Meta;
  route: Route;
  screen: Screen;
  onAppScreen: boolean;
  menuOpen: boolean;
  onToggleMenu: () => void;
  sidebarCollapsed: boolean;
  sidebarCollapseRef: RefObject<HTMLButtonElement | null>;
  onToggleSidebar: () => void;
  setAppBreadcrumbTarget: (node: HTMLSpanElement | null) => void;
  setAppActionsTarget: (node: HTMLDivElement | null) => void;
  headerOrgName: string;
  settingsCrumb: string | null;
  headerSearchRef: RefObject<HeaderSearchHandle | null>;
  wikiDiscovery: boolean;
  authEpoch: string;
  privateAssistantView: boolean;
  localAssignmentTodos: readonly HostedLocalAssignmentTodo[] | undefined;
  assignmentStatus: AssignmentReadStatus | undefined;
  onOpenHomeWork: (id: string) => void;
  trialStatus: TrialBannerState | null;
  boardReadOnly: boolean;
  health: Health | null | "unavailable";
  viewerAccess: "checking" | "unavailable";
  recheckFinished: boolean;
  onRefresh: () => void;
  onReload: () => void;
  hrefFor: (route: Route) => string;
}

export function WorkspaceHeader({
  meta,
  route,
  screen,
  onAppScreen,
  menuOpen,
  onToggleMenu,
  sidebarCollapsed,
  sidebarCollapseRef,
  onToggleSidebar,
  setAppBreadcrumbTarget,
  setAppActionsTarget,
  headerOrgName,
  settingsCrumb,
  headerSearchRef,
  wikiDiscovery,
  authEpoch,
  privateAssistantView,
  localAssignmentTodos,
  assignmentStatus,
  onOpenHomeWork,
  trialStatus,
  boardReadOnly,
  health,
  viewerAccess,
  recheckFinished,
  onRefresh,
  onReload,
  hrefFor,
}: WorkspaceHeaderProps) {
  const { t } = useLocale();
  return (
    <header data-home-header={screen === "home" || undefined} data-installed-app={onAppScreen || undefined} className="app-header sticky top-0 z-10 flex items-center gap-2 sm:gap-3 px-4 lg:pr-8 border-b border-ink-700 bg-ink-900/95 backdrop-blur">
      <button
        onClick={onToggleMenu}
        className="header-menu header-icon -ml-1 shrink-0 gap-1 text-ink-200"
        aria-label={t("Open navigation")}
        aria-expanded={menuOpen}
        aria-controls="mobile-navigation"
      >
        <IconList size={16} />
      </button>
      <div className="desktop-collapse-control">
        <button ref={sidebarCollapseRef} type="button" className="header-icon text-ink-400" aria-label={t(sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar")} aria-expanded={!sidebarCollapsed} aria-controls="desktop-sidebar" title={t(sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar")} onClick={onToggleSidebar}>
          {sidebarCollapsed ? <IconSidebarExpand size={16} /> : <IconSidebarCollapse size={16} />}
        </button>
      </div>
      <nav className="header-breadcrumb min-w-0 flex-1" aria-label={t("Breadcrumb")}>
        {onAppScreen ? (
          <>
            <Link href={hrefFor({ screen: "apps", project: null, name: null })}>{t("Apps")}</Link>
            <span key="app-breadcrumb-target" ref={setAppBreadcrumbTarget} className="app-header-location-target" />
          </>
        ) : (
          <>
        {/* The organisation's display name, or the board's neutral
            label — never a hostname or project mistaken for an org. */}
        <span className="header-org hidden truncate font-medium text-ink-100 sm:inline" title={headerOrgName}>{headerOrgName}</span>
        <span key="org-sep" className="hidden sm:inline text-ink-600" aria-hidden="true">/</span>
        {route.screen === "projects" && route.slug ? (
          <>
            <Link href={hrefFor({ screen: "projects", slug: null, section: "overview" })} className="hidden sm:inline-flex">{t("Projects")}</Link>
            <span className="hidden sm:inline text-ink-600" aria-hidden="true">/</span>
            <span className="truncate text-ink-100" title={route.slug}>{route.slug}</span>
          </>
        ) : settingsCrumb ? (
          <>
            <Link href={hrefFor(settingsHomeRoute)} className="hidden sm:inline truncate text-ink-400">{t("Settings")}</Link>
            <span className="hidden sm:inline text-ink-600" aria-hidden="true">/</span>
            <span className="truncate text-ink-100">{t(settingsCrumb)}</span>
          </>
        ) : <span className="truncate text-ink-200 capitalize">{route.screen === "issue" ? route.id : t(SCREEN_LABEL[screen])}</span>}
          </>
        )}
      </nav>

      <HeaderSearch
        ref={headerSearchRef}
        noWiki={!wikiAvailable(meta)}
        wikiDiscovery={wikiDiscovery && route.screen === "wiki"}
        issueCatalog={resources.issues}
        navHref={hrefFor}
      />

      {humanThreadsAvailable(meta) && (
        <NotificationInbox
          authEpoch={authEpoch}
          reserveBell={meta?.signed_in === true}
          localAssignmentTodos={privateAssistantView ? undefined : localAssignmentTodos}
          assignmentStatus={assignmentStatus}
          onOpenIssue={onOpenHomeWork}
        />
      )}
      {trialStatus !== null && <MobileTrialPill status={trialStatus} />}
      <div className="app-header-utilities ml-auto flex items-center gap-1 shrink-0">
        <StatusChips
          variant="header"
          readOnly={boardReadOnly}
          health={health}
          hosted={meta?.hosted === true}
          onRefresh={onRefresh}
        >
          <SignIn meta={meta} onChange={onRefresh} access={viewerAccess} recheckFinished={recheckFinished} onRetryWorkspace={onReload} />
        </StatusChips>
        {meta?.signed_in !== true && <div className="header-local-preferences contents"><LocalLanguage /><ThemeToggle /></div>}
      </div>
      {onAppScreen && <div ref={setAppActionsTarget} className="app-header-actions-target" />}
    </header>
  );
}
