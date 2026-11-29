import { useEffect, useMemo } from "react";
import { useLocale } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery, useResource } from "../../lib/useResource";
import { IconClose } from "../../ui/icons";
import Link from "../../ui/Link";
import { requestComposerFocus, setComposerDraft, composerDraftState } from "../app-shell/chat/composerStore";
import type { ProjectRefFilter, ProjectRefSection } from "../home/chatCards";
import { appendComposerDraft } from "../home/composerFill";
import { PRIORITY_CHIP, STATUS_CHIP } from "../issues/chips";
import Milestones from "../projects/Milestones";
import {
  filterProjectIssues,
  isIssueBlocked,
  projectStats,
  resolveProjectAccess,
  stepQueueIssue,
  type ProjectViewRef,
} from "./boardView";
import {
  closeProjectDrillInIssue,
  openProjectDrillInIssue,
  setProjectViewFilter,
  setProjectViewSection,
  useCanvas,
} from "./canvasStore";
import IssueViewBody from "./IssueViewBody";

const FILTERS: readonly ProjectRefFilter[] = ["all", "blocked", "review", "p1"];

export default function ProjectViewBody({
  tabId,
  view,
  conversation,
  composerKey,
  sheet,
  expanded,
  canExpand,
  onExpand,
  onClose,
  onPaneClose,
  milestonesEnabled = true,
}: {
  tabId: string;
  view: ProjectViewRef;
  conversation: string | null;
  composerKey: string | null;
  sheet: boolean;
  expanded: boolean;
  canExpand: boolean;
  onExpand: () => void;
  onClose: () => void;
  onPaneClose?: () => void;
  milestonesEnabled?: boolean;
}) {
  const { t, formatNumber } = useLocale();
  const canvas = useCanvas();
  const projectsState = useQuery(resources.projects);
  const issuesState = useQuery(resources.issues);
  const milestonesResource = resources.milestones(view.project);
  const milestonesState = useResource(milestonesResource);
  useEffect(() => {
    if (milestonesEnabled) void milestonesResource.revalidate();
  }, [milestonesEnabled, milestonesResource]);

  const { projectRow, restricted } = resolveProjectAccess(
    view.project,
    projectsState,
    milestonesEnabled ? milestonesState : null,
  );

  const displayTitle = projectRow?.name?.trim() || view.title;
  const allIssues = issuesState.data ?? [];
  const stats = useMemo(() => projectStats(allIssues, view.project), [allIssues, view.project]);
  const filteredIssues = useMemo(
    () => filterProjectIssues(allIssues, view.project, view.filter),
    [allIssues, view.project, view.filter],
  );

  // Layered Escape: PDF overlay (if open) closes first via PdfOverlayDrawer/CanvasDrawer;
  // otherwise Escape peels off the drill-in Issue sheet before Canvas itself collapses/closes.
  const drillIssueId = view.issueId;
  const hasPdfOverlay = canvas.pdfOverlay !== null;
  useEffect(() => {
    if (!drillIssueId || hasPdfOverlay) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      closeProjectDrillInIssue(tabId);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [drillIssueId, hasPdfOverlay, tabId]);

  const askAboutProject = () => {
    if (!composerKey || restricted) return;
    const lead = `Regarding project ${view.project} (${displayTitle}): `;
    const cur = composerDraftState(composerKey).text;
    if (!cur.includes(view.project)) {
      setComposerDraft(composerKey, appendComposerDraft(cur, lead));
    }
    requestComposerFocus(composerKey);
    if (sheet) onClose();
  };

  const activeMode: "issues" | "board" | "milestones" =
    view.section === "board"
      ? "board"
      : view.section === "milestones" && milestonesEnabled
        ? "milestones"
        : "issues";

  const viewTabs: readonly { id: ProjectRefSection; label: string }[] = milestonesEnabled
    ? [
        { id: "issues", label: t("List") },
        { id: "board", label: t("Board") },
        { id: "milestones", label: t("Milestones") },
      ]
    : [
        { id: "issues", label: t("List") },
        { id: "board", label: t("Board") },
      ];

  const filterLabels: Record<ProjectRefFilter, string> = {
    all: t("All"),
    blocked: t("Blocked"),
    review: t("In Review"),
    p1: "P1+",
  };

  const queueStep = drillIssueId ? stepQueueIssue(filteredIssues, drillIssueId) : null;

  const chromeControls = (
    <div className="cv-doc-actions">
      {!restricted ? (
        <button
          type="button"
          className="btn btn-ghost"
          disabled={!composerKey}
          onClick={askAboutProject}
          data-project-ask
        >
          {t("Ask about this")}
        </button>
      ) : null}
      {!restricted ? (
        <Link className="btn btn-ghost" href={`/projects/${encodeURIComponent(view.project)}`}>
          {t("Open project")} ↗
        </Link>
      ) : null}
      {!sheet ? (
        <button
          type="button"
          className="cv-iconbtn"
          onClick={onExpand}
          disabled={!canExpand}
          aria-pressed={expanded}
          aria-label={t(expanded ? "Collapse canvas" : "Expand canvas")}
        >
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
            {expanded ? <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" /> : <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />}
          </svg>
        </button>
      ) : null}
      <button
        type="button"
        className="cv-iconbtn cv-board-close"
        onClick={onPaneClose ?? onClose}
        aria-label={t(onPaneClose ? "Close pane" : "Close canvas")}
      >
        <IconClose size={12} />
      </button>
    </div>
  );

  if (restricted) {
    return (
      <div className="cv-board-wrap" data-project-view={view.project} data-access-state={restricted}>
        <div className="cv-board-scroll cv-doc-scroll">
          <div className="cv-doc-crumb-row">
            <div className="cv-doc-crumb">
              {sheet ? (
                <button
                  type="button"
                  className="cv-iconbtn cv-back"
                  onClick={onClose}
                  aria-label={t("Back to chat")}
                >
                  <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                    <path d="m15 18-6-6 6-6" />
                  </svg>
                </button>
              ) : null}
              <span className="num">{view.project}</span>
            </div>
            {chromeControls}
          </div>
          <div className="cv-board-empty" role="status">
            <strong>{restricted === "denied" ? t("No access") : t("Not found")}</strong>
            <p className="text-label text-ink-400 m-0">
              {restricted === "denied"
                ? t("You do not have permission to view this project.")
                : t("This project is unavailable or archived.")}
            </p>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="cv-board-wrap" data-project-view={view.project}>
      <div className="cv-board-scroll cv-doc-scroll">
        <div className="cv-doc-crumb-row" data-project-canvas-head>
          <div className="cv-doc-crumb">
            {sheet ? (
              <button
                type="button"
                className="cv-iconbtn cv-back"
                onClick={onClose}
                aria-label={t("Back to chat")}
              >
                <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                  <path d="m15 18-6-6 6-6" />
                </svg>
              </button>
            ) : null}
            <span className="cv-doc-id num">{projectRow?.prefix ?? view.project.toUpperCase()}</span>
            <span>·</span>
            <span className="num">{view.project}</span>
          </div>
          {chromeControls}
        </div>

        <h1 className="cv-doc-title" title={displayTitle}>
          {displayTitle}
        </h1>
        {projectRow?.goal ? <p className="text-label text-ink-300 m-0">{projectRow.goal}</p> : null}

        <div className="cv-stat-strip num" data-project-stat-strip>
          <span>
            <strong>{stats.progressPct}%</strong> {t("complete")}
          </span>
          <span className="cv-stat-bar" aria-hidden>
            <span style={{ width: `${stats.progressPct}%` }} />
          </span>
          <span>
            <strong>{stats.open}</strong> {t("open")}
          </span>
          <span>
            <strong>{stats.doing}</strong> {t("doing")}
          </span>
          <span>
            <strong>{stats.review}</strong> {t("review")}
          </span>
          <span className={stats.blocked > 0 ? "text-fail" : undefined}>
            <strong>{stats.blocked}</strong> {t("blocked")}
          </span>
        </div>

        <div className="cv-ctrl-row">
          {activeMode === "issues" ? (
            <div className="cv-filter-bar" role="group" aria-label={t("Filter issues")}>
              {FILTERS.map((flt) => (
                <button
                  key={flt}
                  type="button"
                  className="cv-filter-chip"
                  aria-pressed={view.filter === flt}
                  data-project-filter={flt}
                  onClick={() => setProjectViewFilter(tabId, flt)}
                >
                  {filterLabels[flt]}
                </button>
              ))}
              <span className="num text-micro text-ink-400">
                {formatNumber(filteredIssues.length)}
              </span>
            </div>
          ) : (
            <span className="num text-micro text-ink-400">
              {stats.total} {t("issues")}
            </span>
          )}
          <div className="cv-seg-tabs ml-auto" role="tablist" aria-label={t("Project sections")}>
            {viewTabs.map((sec) => (
              <button
                key={sec.id}
                type="button"
                role="tab"
                aria-selected={activeMode === sec.id}
                className="cv-seg-tab"
                data-project-section={sec.id}
                onClick={() => setProjectViewSection(tabId, sec.id)}
              >
                {sec.label}
              </button>
            ))}
          </div>
        </div>

        {activeMode === "issues" ? (
          <div className="cv-board-panel" data-project-panel="issues">
            {filteredIssues.length === 0 ? (
              <p className="text-label text-ink-400 m-0">{t("No matching issues.")}</p>
            ) : (
              <div className="cv-hairline-list">
                {filteredIssues.map((issue) => (
                  <button
                    key={issue.id}
                    type="button"
                    className="cv-hairline-row"
                    data-open-drill={issue.id}
                    onClick={() => openProjectDrillInIssue(tabId, issue.id)}
                  >
                    <span className="cv-hairline-id num">{issue.id}</span>
                    <span className="cv-hairline-title">{issue.title}</span>
                    <span className="cv-hairline-meta">
                      {isIssueBlocked(issue) ? (
                        <span className="chip bg-fail/15 text-fail">{t("Blocked")}</span>
                      ) : null}
                      <span className={`chip num ${PRIORITY_CHIP[issue.priority] ?? ""}`}>
                        {issue.priority}
                      </span>
                      <span className={`chip ${STATUS_CHIP[issue.status] ?? ""}`}>
                        {t(issue.status)}
                      </span>
                    </span>
                  </button>
                ))}
              </div>
            )}
          </div>
        ) : null}

        {activeMode === "milestones" ? (
          <div className="cv-board-panel" data-project-panel="milestones">
            <Milestones
              project={view.project}
              issues={issuesState}
              onOpenIssue={(id) => openProjectDrillInIssue(tabId, id)}
              embedded
            />
          </div>
        ) : null}

        {activeMode === "board" ? (
          <div className="cv-board-panel cv-mini-board" data-project-panel="board">
            {(
              [
                ["backlog_ready", t("Backlog / Ready"), ["backlog", "ready"]],
                ["doing", t("Doing"), ["doing"]],
                ["review_done", t("Review / Done"), ["review", "done"]],
              ] as const
            ).map(([colKey, colLabel, statuses]) => {
              const colIssues = allIssues.filter(
                (i) => i.project === view.project && (statuses as readonly string[]).includes(i.status),
              );
              return (
                <section key={colKey} className="cv-board-col">
                  <header className="cv-board-col-head">
                    <span>{colLabel}</span>
                    <span className="num">{colIssues.length}</span>
                  </header>
                  <div className="cv-board-col-cards">
                    {colIssues.map((issue) => (
                      <button
                        key={issue.id}
                        type="button"
                        className="cv-mini-card"
                        data-open-drill={issue.id}
                        onClick={() => openProjectDrillInIssue(tabId, issue.id)}
                      >
                        <div className="flex items-center gap-1.5">
                          <span className="num text-micro text-ink-400">{issue.id}</span>
                          <span className={`chip num ${PRIORITY_CHIP[issue.priority] ?? ""}`}>
                            {issue.priority}
                          </span>
                        </div>
                        <span className="text-label text-ink-100 text-left">{issue.title}</span>
                      </button>
                    ))}
                  </div>
                </section>
              );
            })}
          </div>
        ) : null}
      </div>

      {drillIssueId ? (
        <div className="cv-sheet-layer" data-project-drill-layer>
          <div
            className="cv-peek-strip"
            aria-label={t("Back to project")}
            title={t("Back to project")}
            data-project-peek-strip
            onClick={() => closeProjectDrillInIssue(tabId)}
          >
            <span className="cv-peek-label num">{view.project.toUpperCase()}</span>
          </div>
          <section
            className="cv-sheet-panel"
            role="dialog"
            aria-label={`${drillIssueId}`}
            data-project-drill-sheet={drillIssueId}
          >
            <IssueViewBody
              key={drillIssueId}
              view={{
                issue: drillIssueId,
                project: view.project,
                title: allIssues.find((i) => i.id === drillIssueId)?.title ?? drillIssueId,
                tab: "overview",
                trayArtifactId: null,
                traySnap: "peek",
                swapped: false,
              }}
              conversation={conversation}
              composerKey={composerKey}
              sheet={sheet}
              expanded={expanded}
              canExpand={false}
              onExpand={onExpand}
              onClose={() => closeProjectDrillInIssue(tabId)}
              embedded={{
                projectTitle: displayTitle,
                onBack: () => closeProjectDrillInIssue(tabId),
                onSelectIssue: (id) => openProjectDrillInIssue(tabId, id),
                ...(queueStep && queueStep.total > 0
                  ? {
                      queue: {
                        index: queueStep.index,
                        total: queueStep.total,
                        prevId: queueStep.prevId,
                        nextId: queueStep.nextId,
                      },
                    }
                  : {}),
              }}
            />
          </section>
        </div>
      ) : null}
    </div>
  );
}
