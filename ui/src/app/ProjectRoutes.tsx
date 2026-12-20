import { useLayoutEffect, useRef } from "react";
import { privateReadsAllowed, privateSessionGeneration } from "../lib/privateSession";
import {
  kickoffBlock as operatorKickoffBlock,
  policyBlock,
} from "../features/auth/gate";
import type { StagedWrite } from "../features/decisions/stagedWrite";
import { documentsViewer } from "../features/documents/documentsAccess";
import type { PolicyView } from "../features/projects/policyContract";
import type { Viewer } from "../features/projects/work";
import type { WriteResp } from "../lib/api";
import type { Resource, ResourceState } from "../lib/cache";
import type { BoardFilters } from "../lib/filters";
import { useLocale } from "../lib/locale";
import { resources } from "../lib/resources";
import { locationHref, type AppLocation, type Route } from "../lib/router";
import type { AgentsPayload, Health, IssueCard, Meta, Project } from "../lib/types";
import type { ProjectView } from "../lib/urlState";
import { wikiAvailable } from "../lib/wikiAvailable";
import Button from "../ui/Button";
import PageState from "../ui/PageState";
import type { ToastMsg } from "../ui/Toast";
import {
  Board,
  Context,
  DocumentsScreen,
  Epics,
  IssuePage,
  Milestones,
  Plan,
  ProjectFinancials,
  ProjectSettings,
  ProjectsOverview,
  Timeline,
  update,
} from "./lazyRoutes";

export interface ArchivedProjectsSnapshot {
  supported: boolean;
  projects: Project[] | null;
  loading: boolean;
  error: string | null;
}

export interface ProjectRoutesProps {
  loc: AppLocation;
  route: Route;
  search: string;
  meta: Meta;
  project: string;
  projects: Project[];
  seedCard: IssueCard | null;
  issuesState: ResourceState<IssueCard[]>;
  archivedProjectsState: ArchivedProjectsSnapshot;
  archivedIssuesState: ResourceState<IssueCard[]>;
  viewedProjectArchived: boolean;
  viewedProjectPolicy: PolicyView | null;
  boardProject: string | null;
  issueList: Resource<IssueCard[]>;
  agents: AgentsPayload | null;
  health: Health | null | "unavailable";
  view: ProjectView;
  setView: (v: ProjectView) => void;
  query: string;
  setQuery: (q: string) => void;
  filters: BoardFilters;
  setFilters: (f: BoardFilters) => void;
  readOnly: boolean;
  block: string | null;
  projectReadOnly: boolean;
  projectWriteBlock: string | null;
  hosted: boolean | undefined;
  viewerSub: string | null;
  actor: string;
  viewer: Viewer;
  accessOperator: boolean | null;
  milestonesOn: boolean;
  workflowsOn: boolean;
  documentsHosted: boolean;
  managedFiles: boolean;
  stagedActions: readonly StagedWrite[];
  hrefFor: (route: Route) => string;
  goRoute: (route: Route) => void;
  openIssue: (id: string, project?: string | null) => void;
  moveIssue: (issue: IssueCard, status: string) => void;
  applyWrite: (resp: WriteResp, verb: string) => void;
  writeError: (e: unknown, verb: string) => void;
  handleLifecycleChange: () => void;
  onRetryArchived: () => void;
  say: (kind: ToastMsg["kind"], text: string) => void;
}

export function ProjectRoutes({
  loc,
  route,
  search,
  meta,
  project,
  projects,
  seedCard,
  issuesState,
  archivedProjectsState,
  archivedIssuesState,
  viewedProjectArchived,
  viewedProjectPolicy,
  boardProject,
  issueList,
  agents,
  health,
  view,
  setView,
  query,
  setQuery,
  filters,
  setFilters,
  readOnly,
  block,
  projectReadOnly,
  projectWriteBlock,
  hosted,
  viewerSub,
  actor,
  viewer,
  accessOperator,
  milestonesOn,
  workflowsOn,
  documentsHosted,
  managedFiles,
  stagedActions,
  hrefFor,
  goRoute,
  openIssue,
  moveIssue,
  applyWrite,
  writeError,
  handleLifecycleChange,
  onRetryArchived,
  say,
}: ProjectRoutesProps) {
  const { t } = useLocale();
  // Markdown and older boards give us just an ID. Resolve only the clicked
  // ticket, and never redirect a later navigation or a different session.
  const opening = useRef(0);
  useLayoutEffect(() => () => { opening.current++; }, [loc]);
  const openById = async (id: string) => {
    const request = ++opening.current;
    if (!privateReadsAllowed()) return;
    if (!/^[\w-]+$/.test(id)) {
      say("err", t("Issue unavailable"));
      return;
    }
    const generation = privateSessionGeneration();
    const target = resources.issue(id);
    await target.refresh();
    if (request !== opening.current || generation !== privateSessionGeneration() || !privateReadsAllowed()) return;
    const { data, status } = target.get();
    if (status !== "ok" || data?.id !== id || !data.project) {
      say("err", `${id}: ${t("Issue unavailable")}`);
      return;
    }
    update((current) => ({
      ...current,
      openId: null,
      project: data.project,
      route: { screen: "issue", project: data.project, id, tab: "overview" },
    }));
  };
  const retryIssues = () => {
    if (viewedProjectArchived) onRetryArchived();
    else void issueList.refresh();
  };
  return (
    <>
      {route.screen === "projects" && route.section === "overview" && (
        <ProjectsOverview
          project={project}
          projects={projects}
          issues={viewedProjectArchived ? archivedIssuesState : issuesState}
          onOpenIssue={openIssue}
          onRetry={retryIssues}
          milestonesEnabled={milestonesOn}
          workflowsEnabled={workflowsOn}
          archivedTab={route.slug === null && route.archived === true}
          activeHref={hrefFor({ screen: "projects", slug: null, section: "overview" })}
          archivedHref={hrefFor({ screen: "projects", slug: null, section: "overview", archived: true })}
          archivedProjects={archivedProjectsState.projects}
          archivedLoading={archivedProjectsState.loading}
          archivedError={archivedProjectsState.error}
          archivedSupported={archivedProjectsState.supported}
          onRetryArchived={onRetryArchived}
          canCreateProject={accessOperator === true && !readOnly}
          hosted={meta?.hosted === true}
          projectPolicy={route.slug ? viewedProjectPolicy : null}
          onProjectCreated={(created) => {
            say("ok", `${t("Created project")} ${created.project.name || created.project.key}`);
          }}
        />
      )}
      {route.screen === "projects" && route.slug && route.section === "timeline" && hosted !== undefined && (
        <Timeline
          key={route.slug}
          project={route.slug}
          hosted={hosted}
          onOpenIssue={(id) => openIssue(id, route.slug)}
          browseHref={hrefFor({ screen: "projects", slug: route.slug, section: "issues" })}
        />
      )}
      {route.screen === "projects" && route.slug && route.section === "documents" && (
        <DocumentsScreen
          project={route.slug}
          hosted={documentsHosted}
          viewer={documentsViewer({ sub: viewerSub, operator: accessOperator, readOnly: readOnly || projectReadOnly })}
          archived={route.archived === true}
          stage={route.stage}
          hrefFor={hrefFor}
          onOpenIssue={openIssue}
        />
      )}
      {route.screen === "projects" && route.slug && route.section === "financials" && (() => {
        const viewedProject =
          projects.find((item) => item.key === route.slug) ??
          archivedProjectsState.projects?.find((item) => item.key === route.slug) ??
          null;
        return (
          <div className="px-4 lg:px-8 py-6 max-w-6xl">
            <ProjectFinancials
              project={route.slug}
              projectTitle={viewedProject?.name || route.slug}
              clientName={viewedProject?.client || undefined}
              readOnly={readOnly || projectReadOnly}
              onToast={(msg) => say("ok", msg)}
            />
          </div>
        );
      })()}
      {route.screen === "projects" && route.slug && route.section === "settings" && (
        <ProjectSettings
          project={route.slug}
          projectInfo={
            projects.find((item) => item.key === route.slug) ??
            archivedProjectsState.projects?.find((item) => item.key === route.slug) ??
            null
          }
          block={policyBlock(meta)}
          sessionBlock={block}
          archived={viewedProjectArchived}
          hosted={meta ? meta.hosted === true || meta.session?.origin === "public" : null}
          tab={route.settingsTab ?? "general"}
          onSelectTab={(nextTab) =>
            goRoute({
              screen: "projects",
              slug: route.slug,
              section: "settings",
              ...(nextTab !== "general" ? { settingsTab: nextTab } : {}),
            })
          }
          onLifecycleChange={handleLifecycleChange}
          onToast={(text) => say("ok", text)}
        />
      )}
      {route.screen === "issue" && (
        <IssuePage
          project={route.project}
          id={route.id}
          tab={route.tab}
          approvalId={route.approvalId ?? null}
          tabHref={(tab) => locationHref({ ...loc, route: { ...route, tab } }, search)}
          seedCard={seedCard}
          agents={agents ?? null}
          readOnly={projectReadOnly}
          writeBlock={projectWriteBlock}
          kickoffBlock={projectWriteBlock ?? operatorKickoffBlock(meta)}
          hosted={meta?.hosted === true}
          viewerSub={viewerSub}
          canLocalDispatch={meta?.settings_sections?.includes("daemons") === true}
          daemonsHref={meta?.settings_sections?.includes("daemons") ? hrefFor({ screen: "settings", section: "daemons" }) : undefined}
          managedFiles={managedFiles}
          projectRepos={projects.find((p) => p.key === route.project)?.repos ?? null}
          stagedActions={stagedActions}
          onWrite={applyWrite}
          onError={writeError}
          onOpen={openById}
          planHref={hrefFor({ screen: "home" })}
          onToast={(text) => say("ok", text)}
        />
      )}
      {route.screen === "projects" && route.section === "issues" && (
        <Board
          issues={viewedProjectArchived ? archivedIssuesState : issuesState}
          workspaceIssueCatalog={boardProject !== null && !viewedProjectArchived ? resources.issues : undefined}
          onRetry={retryIssues}
          projects={projects}
          agents={agents}
          health={health}
          project={project}
          view={view}
          onView={setView}
          query={query}
          readOnly={projectReadOnly || meta === null}
          sessionId={meta === null ? undefined : meta.session?.id ?? null}
          hosted={meta?.hosted === true}
          actor={actor}
          onQuery={setQuery}
          filters={filters}
          onFilters={setFilters}
          onOpen={openIssue}
          onMove={moveIssue}
          onCreated={applyWrite}
          onError={writeError}
          onAgents={() => goRoute({ screen: "agents", alias: null })}
        />
      )}
      {route.screen === "projects" && route.slug && route.section === "plan" && (
        <Plan
          project={route.slug}
          issues={viewedProjectArchived ? archivedIssuesState : issuesState}
          viewer={{ ...viewer, readOnly: projectReadOnly }}
          milestonesEnabled={milestonesOn}
          onOpenIssue={openIssue}
          onRetry={retryIssues}
        />
      )}
      {route.screen === "projects" && route.slug && route.section === "epics" && (
        <Epics
          project={route.slug}
          issues={viewedProjectArchived ? archivedIssuesState : issuesState}
          viewer={{ ...viewer, readOnly: projectReadOnly }}
          onOpenIssue={openIssue}
          onRetry={retryIssues}
        />
      )}
      {route.screen === "projects" && route.slug && route.section === "milestones" && (
        milestonesOn ? (
          <Milestones
            project={route.slug}
            issues={viewedProjectArchived ? archivedIssuesState : issuesState}
            onOpenIssue={openIssue}
          />
        ) : (
          <PageState title={t("Milestones are not available here")} actions={<Button href={hrefFor({ screen: "projects", slug: route.slug, section: "overview" })}>{t("Project overview")}</Button>}>
            {t("This hosted workspace does not serve project milestones.")}
          </PageState>
        )
      )}
      {route.screen === "projects" && route.slug && route.section === "workflows" && (
        workflowsOn ? (
          <Context
            noWiki={!wikiAvailable(meta)}
            hosted={hosted}
            viewerSub={viewerSub}
            readOnly={projectReadOnly}
            readOnlyReason={projectWriteBlock}
            actor={actor}
            onToast={say}
            navHref={hrefFor}
            project={route.slug}
            workflowsEnabled={workflowsOn}
            initialSubtab="workflows"
            workflowsProps={{
              viewer: { ...viewer, readOnly: projectReadOnly },
              onOpenIssue: (id) => openIssue(id, route.slug),
              onHome: () => goRoute({ screen: "home" }),
            }}
          />
        ) : (
          <PageState title={t("Workflows live in Apps")} actions={<Button href="/apps">{t("Apps")}</Button>}>
            {t("Hosted workspaces run workflows through installed apps.")}
          </PageState>
        )
      )}
      {route.screen === "projects" && route.section === "context" && (
        <Context
          noWiki={!wikiAvailable(meta)}
          hosted={hosted}
          viewerSub={viewerSub}
          readOnly={projectReadOnly}
          readOnlyReason={projectWriteBlock}
          actor={actor}
          onToast={say}
          navHref={hrefFor}
          project={project}
          workflowsEnabled={workflowsOn}
          initialSubtab="knowledge"
          workflowsProps={{
            viewer: { ...viewer, readOnly: projectReadOnly },
            onOpenIssue: (id) => openIssue(id, route.slug),
            onHome: () => goRoute({ screen: "home" }),
          }}
        />
      )}
    </>
  );
}
