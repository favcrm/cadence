import type { AgentTab } from "../features/agents/agentTabModel";
import type { ActiveInstallation } from "../features/app-shell/AppShell";
import { documentsViewer } from "../features/documents/documentsAccess";
import type { Viewer } from "../features/projects/work";
import type { InstallationsState } from "../features/workspace-apps/useInstallations";
import type { ResourceState } from "../lib/cache";
import { useLocale } from "../lib/locale";
import { resources } from "../lib/resources";
import type { Route, SettingsSection } from "../lib/router";
import type { AgentsPayload, Health, IssueCard, Meta, Project } from "../lib/types";
import { wikiAvailable } from "../lib/wikiAvailable";
import Button from "../ui/Button";
import Link from "../ui/Link";
import PageState from "../ui/PageState";
import type { ToastMsg } from "../ui/Toast";
import {
  Agents,
  AppDetail,
  Apps,
  CatalogDetail,
  CredentialAuthorize,
  CredentialEntry,
  DocumentsScreen,
  Explorer,
  JobHistory,
  ManageApp,
  Outbox,
  Setup,
  ThreadsPage,
  update,
  Wiki,
} from "./lazyRoutes";
import { SettingsRoutes } from "./SettingsRoutes";
import { WorkspaceAppEntry } from "./WorkspaceAppEntry";

export interface WorkspaceRoutesProps {
  route: Route;
  href: string;
  search: string;
  meta: Meta;
  project: string;
  projects: Project[];
  agentsState: ResourceState<AgentsPayload>;
  issuesState: ResourceState<IssueCard[]>;
  health: Health | null | "unavailable";
  viewer: Viewer;
  viewerSub: string | null;
  accessOperator: boolean | null;
  actor: string;
  readOnly: boolean;
  boardReadOnly: boolean;
  block: string | null;
  hosted: boolean | undefined;
  hostedBoard: boolean;
  hostedRemovalEnabled: boolean;
  automaticUpdatesOn: boolean;
  appAgentSession: string | null;
  installations: InstallationsState;
  listReader: boolean;
  memberHome: boolean;
  recheckFinished: boolean;
  appBreadcrumbTarget: HTMLElement | null;
  appActionsTarget: HTMLElement | null;
  screenLaunchScope: boolean;
  managedFiles: boolean;
  wikiDiscovery: boolean;
  wikiAgentEmail: boolean;
  workConversationsOn: boolean;
  humanThreadsOn: boolean;
  documentsHosted: boolean;
  emailAvailable: boolean;
  settingsTarget: SettingsSection | null;
  personalIdentity: string;
  partialUpdates: boolean;
  warmAppOnIntent: (installId: string, targetHref: string) => boolean;
  reportInstallation: (installation: ActiveInstallation | null) => void;
  retryAccess: () => void;
  openAgent: (alias: string | null, tab?: AgentTab, profileId?: string) => void;
  onWikiSearch: (trigger: HTMLElement) => void;
  openThreadsWork: (id: string) => void;
  threadDrawerId: string | null;
  onThreadTarget: (target: { id: string; project: string } | null) => void;
  hrefFor: (route: Route) => string;
  filterHref: (key: string) => string;
  goRoute: (route: Route) => void;
  openIssue: (id: string, project?: string | null) => void;
  writeError: (e: unknown, verb: string) => void;
  reload: () => void;
  refresh: () => void;
  say: (kind: ToastMsg["kind"], text: string) => void;
}

export function WorkspaceRoutes({
  route,
  href,
  search,
  meta,
  project,
  projects,
  agentsState,
  issuesState,
  health,
  viewer,
  viewerSub,
  accessOperator,
  actor,
  readOnly,
  boardReadOnly,
  block,
  hosted,
  hostedBoard,
  hostedRemovalEnabled,
  automaticUpdatesOn,
  appAgentSession,
  installations,
  listReader,
  memberHome,
  recheckFinished,
  appBreadcrumbTarget,
  appActionsTarget,
  screenLaunchScope,
  managedFiles,
  wikiDiscovery,
  wikiAgentEmail,
  workConversationsOn,
  humanThreadsOn,
  documentsHosted,
  emailAvailable,
  settingsTarget,
  personalIdentity,
  partialUpdates,
  warmAppOnIntent,
  reportInstallation,
  retryAccess,
  openAgent,
  onWikiSearch,
  openThreadsWork,
  threadDrawerId,
  onThreadTarget,
  hrefFor,
  filterHref,
  goRoute,
  openIssue,
  writeError,
  reload,
  refresh,
  say,
}: WorkspaceRoutesProps) {
  const { t } = useLocale();
  const screen = route.screen;
  return (
    <>
      {route.screen === "apps" && !route.project && (
        <Apps key={`${viewer.operator}:${viewer.readOnly}`} viewer={viewer} installationsList={installations.list} hosted={hostedBoard} hostedRemovalEnabled={hostedRemovalEnabled} warmAppOnIntent={warmAppOnIntent} />
      )}
      {route.screen === "appsExplore" && (
        <Explorer viewer={viewer} />
      )}
      {route.screen === "appsCatalog" && (
        <CatalogDetail key={route.id} id={route.id} viewer={viewer} />
      )}
      {route.screen === "appsManage" && (
        <ManageApp key={route.installId} installId={route.installId} viewer={viewer} automaticUpdatesEnabled={automaticUpdatesOn} appAgentSession={appAgentSession} hosted={hostedBoard} hostedRemovalEnabled={hostedRemovalEnabled} />
      )}
      {(route.screen === "workspaceApp" || route.screen === "workspaceAppKey") && (
        <WorkspaceAppEntry
          route={route}
          search={search}
          installations={installations}
          viewer={viewer}
          // CAD-1537: a member resolves only the canonical app-key route;
          // the retired id route stays unavailable to it.
          listReader={listReader && !(memberHome && route.screen === "workspaceApp")}
          recheckFinished={recheckFinished}
          onRetryWorkspace={reload}
          onInstallation={reportInstallation}
          header={{ breadcrumbs: appBreadcrumbTarget, actions: appActionsTarget }}
          onBack={() => goRoute({ screen: "apps", project: null, name: null })}
          automaticUpdatesEnabled={automaticUpdatesOn}
          screenLaunchScope={screenLaunchScope}
        />
      )}
      {route.screen === "apps" && route.project && route.name && (
        <AppDetail
          project={route.project}
          name={route.name}
          viewer={viewer}
          onOpenIssue={(id) => openIssue(id, route.project)}
          onHome={() => goRoute({ screen: "home" })}
        />
      )}
      {route.screen === "agents" && (
        <Agents
          key={meta.session?.id ?? ""}
          operator={accessOperator}
          onRetryAccess={retryAccess}
          hostedBoard={meta.hosted === true}
          viewerSub={meta.signed_in && viewerSub && !viewerSub.startsWith("operator-token:") ? viewerSub : null}
          sessionId={meta.session?.id ?? null}
          state={agentsState}
          issues={issuesState}
          open={route.alias}
          openProfileId={route.profileId}
          tab={route.tab ?? "overview"}
          routineAgent={route.routineAgent}
          recruit={route.recruit === true}
          recruitRole={route.recruitRole}
          ask={route.ask === true}
          onAsk={() =>
            update((c) => ({ ...c, route: { screen: "agents", alias: null, ask: true } }))
          }
          onOpenAgent={openAgent}
          onToast={say}
          onTab={(tab) =>
            update((c) => ({
              ...c,
              route: { ...route, tab: tab === "overview" ? undefined : tab },
            }))
          }
          onRecruit={(on) =>
            update((c) => ({ ...c, route: { screen: "agents", alias: null, ...(on ? { recruit: true } : {}) } }))
          }
          onOpenIssue={openIssue}
          onRetry={() => void resources.agents.refresh()}
        />
      )}
      {route.screen === "wiki" && (
        !wikiAvailable(meta) ? (
          <PageState
            title={t("The wiki isn’t available on this board.")}
            actions={<Link href={hrefFor({ screen: "home" })}>{t("Back to Home")}</Link>}
          >
            {t("This board carries the tracker, apps and the assistant.")}
          </PageState>
        ) : (
          <Wiki
            hosted={hosted}
            viewerSub={viewerSub}
            operator={meta?.operator ?? null}
            route={route}
            navHref={hrefFor}
            readOnly={readOnly || meta === null}
            readOnlyReason={block}
            actor={actor}
            managedFiles={managedFiles}
            wikiDiscovery={wikiDiscovery}
            onWikiSearch={onWikiSearch}
            agentEmail={wikiAgentEmail}
            onManagedChange={() => void resources.overview.refresh()}
            onToast={say}
          />
        )
      )}
      {route.screen === "threads" && (
        workConversationsOn || humanThreadsOn ? (
          <ThreadsPage
            key={meta.session?.id ?? ""}
            operator={meta.operator === true}
            onOpenWorkItem={openThreadsWork}
            drawerId={threadDrawerId}
            onDrawerTarget={onThreadTarget}
            workConversationsEnabled={workConversationsOn}
            humanThreadsEnabled={humanThreadsOn}
          />
        ) : (
          <PageState title={t("Channels are not available here")} actions={<Button href="/">{t("Home")}</Button>}>
            {t("This hosted workspace does not serve agent or human channels.")}
          </PageState>
        )
      )}
      {route.screen === "credentialEntry" && (
        <CredentialEntry key={route.requestId} requestId={route.requestId} />
      )}
      {route.screen === "credentialAuthorize" && (
        <CredentialAuthorize key={route.requestId} requestId={route.requestId} />
      )}
      {screen === "outbox" && <Outbox operator={meta?.operator === true} onOpenIssue={openIssue} />}
      {route.screen === "activity" && (
        <JobHistory
          stateFilter={route.state ?? "all"}
          onStateFilter={(next) =>
            update(
              (c) => ({
                ...c,
                route: { screen: "activity", ...(next !== "all" ? { state: next } : {}) },
              }),
              { replace: true },
            )
          }
          readOnly={readOnly}
          homeHref={hrefFor({ screen: "home" })}
          onOpenIssue={openIssue}
          onAskFeedItem={
            !readOnly
              ? (item) => {
                  goRoute({ screen: "home" });
                  say("ok", t("Open Home to follow up on {alias}").replace("{alias}", item.alias));
                }
              : undefined
          }
        />
      )}
      {/* CAD-2286: hosted only. A native board, or a hosted one whose probe is
          not available, gets the screen's unavailable state, never a blank body. */}
      {route.screen === "documents" && !managedFiles && (
        <DocumentsScreen
          hosted={documentsHosted}
          viewer={documentsViewer({ sub: viewerSub, operator: accessOperator, readOnly })}
          archived={route.archived}
          stage={route.stage}
          hrefFor={hrefFor}
          onOpenIssue={openIssue}
        />
      )}
      {screen === "setup" && (
        <Setup settingsHref={hrefFor({ screen: "settings", section: "models" })} readOnly={meta ? boardReadOnly : null} />
      )}
      {route.screen === "settings" && (
        <SettingsRoutes
          route={route}
          href={href}
          search={search}
          meta={meta}
          project={project}
          projects={projects}
          health={health}
          hostedBoard={hostedBoard}
          documentsHosted={documentsHosted}
          managedFiles={managedFiles}
          emailAvailable={emailAvailable}
          settingsTarget={settingsTarget}
          readOnly={readOnly}
          boardReadOnly={boardReadOnly}
          viewer={viewer}
          viewerSub={viewerSub}
          personalIdentity={personalIdentity}
          partialUpdates={partialUpdates}
          hrefFor={hrefFor}
          filterHref={filterHref}
          openIssue={openIssue}
          writeError={writeError}
          reload={reload}
          refresh={refresh}
        />
      )}
      {screen === "notFound" && (
        <main className="px-4 lg:px-8 pt-10 pb-9">
          <h1 className="text-section font-semibold text-ink-100">{t("Nothing lives here")}</h1>
          <p className="text-body text-ink-400 mt-2">
            <span className="num break-all">{route.screen === "notFound" ? route.path : ""}</span> {t("is not a page of this board.")}{" "}
            <Link href={hrefFor({ screen: "home" })} className="lnk">
              {t("Go home")}
            </Link>
          </p>
        </main>
      )}
    </>
  );
}
