import { useEffect, useMemo } from "react";
import { useLocale } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import { IconClose } from "../../ui/icons";
import Link from "../../ui/Link";
import { requestComposerFocus, setComposerDraft, composerDraftState } from "../app-shell/chat/composerStore";
import type { ProjectRefFilter, ProjectRefSection } from "../home/chatCards";
import { appendComposerDraft } from "../home/composerFill";
import { classifyProjectError } from "../home/ProjectCard";
import { PRIORITY_CHIP, STATUS_CHIP } from "../issues/chips";
import { checkpointDate, checkpointLabel, currentCheckpoints } from "../projects/roadmap";
import {
  filterProjectIssues,
  isIssueBlocked,
  projectStats,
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

const SECTIONS: readonly ProjectRefSection[] = ["overview", "issues", "milestones", "board"];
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
}) {
  const { locale, t, formatNumber } = useLocale();
  const canvas = useCanvas();
  const projectsState = useQuery(resources.projects);
  const issuesState = useQuery(resources.issues);
  const milestonesState = useQuery(resources.milestones(view.project));

  const projectRow = projectsState.data?.find((p) => p.key === view.project) ?? null;
  const projectsLoaded =
    projectsState.status === "ok" ||
    projectsState.status === "empty" ||
    projectsState.status === "stale";
  const errKind =
    classifyProjectError(projectsState.error, projectsState.discarded) ??
    classifyProjectError(milestonesState.error, milestonesState.discarded);

  const restricted =
    errKind === "denied"
      ? "denied"
      : projectRow !== null
        ? null
        : errKind === "missing" || projectsLoaded || projectsState.status === "failed"
          ? "missing"
          : null;

  const displayTitle = projectRow?.name?.trim() || view.title;
  const allIssues = issuesState.data ?? [];
  const stats = useMemo(() => projectStats(allIssues, view.project), [allIssues, view.project]);
  const filteredIssues = useMemo(
    () => filterProjectIssues(allIssues, view.project, view.filter),
    [allIssues, view.project, view.filter],
  );
  const blockedIssues = useMemo(
    () => filterProjectIssues(allIssues, view.project, "blocked"),
    [allIssues, view.project],
  );
  const milestones = milestonesState.data ?? [];
  const activeMilestones = useMemo(() => currentCheckpoints(milestones), [milestones]);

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

  const sectionLabels: Record<ProjectRefSection, string> = {
    overview: t("Overview"),
    issues: t("Issues"),
    milestones: t("Milestones"),
    board: t("Board"),
  };

  const filterLabels: Record<ProjectRefFilter, string> = {
    all: t("All"),
    blocked: t("Blocked"),
    review: t("In Review"),
    p1: "P1+",
  };

  const queueStep = drillIssueId ? stepQueueIssue(filteredIssues, drillIssueId) : null;

  const head = (
    <header className="cv-head cv-board-head" data-project-canvas-head>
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
      <div className="cv-title-group">
        <span className="arttype num cv-proj-badge">
          {projectRow?.prefix ?? view.project.toUpperCase()}
        </span>
        <span className="cv-title">
          <b title={displayTitle}>{restricted ? view.project : displayTitle}</b>
          {!restricted ? (
            <span className="cv-appview-sub num">
              {stats.total} {t("issues")} · {stats.progressPct}%
            </span>
          ) : null}
        </span>
      </div>
      <div className="cv-board-actions">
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
      </div>
      <button
        type="button"
        className="cv-iconbtn cv-board-close"
        onClick={onPaneClose ?? onClose}
        aria-label={t(onPaneClose ? "Close pane" : "Close canvas")}
      >
        <IconClose size={12} />
      </button>
    </header>
  );

  if (restricted) {
    return (
      <div className="cv-board-wrap" data-project-view={view.project} data-access-state={restricted}>
        {head}
        <div className="cv-body cv-board-body">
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
      {head}
      <div className="cv-project-tabs" role="tablist" aria-label={t("Project sections")}>
        {SECTIONS.map((sec) => (
          <button
            key={sec}
            type="button"
            role="tab"
            aria-selected={view.section === sec}
            className="cv-seg-tab"
            data-project-section={sec}
            onClick={() => setProjectViewSection(tabId, sec)}
          >
            {sectionLabels[sec]}
          </button>
        ))}
      </div>

      <div className="cv-board-scroll">
        {view.section === "overview" ? (
          <div className="cv-board-panel" data-project-panel="overview">
            {projectRow?.goal ? <p className="text-label text-ink-200 m-0">{projectRow.goal}</p> : null}
            <div className="cv-stat-grid num">
              <div className="cv-stat-cell">
                <span>{t("Open")}</span>
                <strong>{stats.open}</strong>
              </div>
              <div className="cv-stat-cell">
                <span>{t("Doing")}</span>
                <strong>{stats.doing}</strong>
              </div>
              <div className="cv-stat-cell">
                <span>{t("Review")}</span>
                <strong>{stats.review}</strong>
              </div>
              <div className="cv-stat-cell">
                <span>{t("Blocked")}</span>
                <strong className={stats.blocked > 0 ? "text-fail" : undefined}>{stats.blocked}</strong>
              </div>
            </div>

            {blockedIssues.length > 0 ? (
              <section className="cv-board-section">
                <h4 className="cv-board-h">{t("Blocked attention")}</h4>
                <div className="cv-issue-list">
                  {blockedIssues.map((issue) => (
                    <button
                      key={issue.id}
                      type="button"
                      className="cv-issue-row"
                      data-open-drill={issue.id}
                      onClick={() => openProjectDrillInIssue(tabId, issue.id)}
                    >
                      <span className="num text-ink-300">{issue.id}</span>
                      <span className="cv-issue-row-title">{issue.title}</span>
                      <span className={`chip num ${PRIORITY_CHIP[issue.priority] ?? ""}`}>
                        {issue.priority}
                      </span>
                    </button>
                  ))}
                </div>
              </section>
            ) : null}

            {activeMilestones.length > 0 ? (
              <section className="cv-board-section">
                <h4 className="cv-board-h">{t("Delivery checkpoints")}</h4>
                <ul className="cv-simple-list">
                  {activeMilestones.map((ms) => (
                    <li key={ms.id}>
                      <strong>{ms.title ?? ms.id}</strong>{" "}
                      <span className="text-micro text-ink-400">
                        · {checkpointLabel(ms, t)}
                        {checkpointDate(ms.target_date, locale)
                          ? ` · ${checkpointDate(ms.target_date, locale)}`
                          : ""}
                      </span>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
          </div>
        ) : null}

        {view.section === "issues" ? (
          <div className="cv-board-panel" data-project-panel="issues">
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
              <span className="num text-micro text-ink-400 ml-auto">
                {formatNumber(filteredIssues.length)}
              </span>
            </div>
            {filteredIssues.length === 0 ? (
              <p className="text-label text-ink-400 m-0">{t("No matching issues.")}</p>
            ) : (
              <div className="cv-issue-list">
                {filteredIssues.map((issue) => (
                  <button
                    key={issue.id}
                    type="button"
                    className="cv-issue-row"
                    data-open-drill={issue.id}
                    onClick={() => openProjectDrillInIssue(tabId, issue.id)}
                  >
                    <span className="num text-ink-300">{issue.id}</span>
                    <span className="cv-issue-row-title">{issue.title}</span>
                    <span className={`chip num ${PRIORITY_CHIP[issue.priority] ?? ""}`}>
                      {issue.priority}
                    </span>
                    <span className={`chip ${STATUS_CHIP[issue.status] ?? ""}`}>
                      {t(issue.status)}
                    </span>
                    {isIssueBlocked(issue) ? (
                      <span className="chip bg-fail/15 text-fail">{t("Blocked")}</span>
                    ) : null}
                  </button>
                ))}
              </div>
            )}
          </div>
        ) : null}

        {view.section === "milestones" ? (
          <div className="cv-board-panel" data-project-panel="milestones">
            {milestones.length === 0 ? (
              <p className="text-label text-ink-400 m-0">{t("No active or planned checkpoints.")}</p>
            ) : (
              <ul className="cv-simple-list">
                {milestones.map((ms) => (
                  <li key={ms.id} className="cv-ms-card">
                    <div className="flex items-center gap-2">
                      <strong>{ms.title ?? ms.id}</strong>
                      <span className="text-micro text-accent">{checkpointLabel(ms, t)}</span>
                      <span className="num text-micro text-ink-400 ml-auto">
                        {Math.round(ms.progress.ratio * 100)}%
                      </span>
                    </div>
                    {ms.exit ? <p className="text-micro text-ink-400 m-0">{ms.exit}</p> : null}
                    {ms.issues.slice(0, 5).map((item) => (
                      <button
                        key={item.id}
                        type="button"
                        className="lnk num text-micro text-left"
                        onClick={() => openProjectDrillInIssue(tabId, item.id)}
                      >
                        {item.id} · {item.title}
                      </button>
                    ))}
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : null}

        {view.section === "board" ? (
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
                projectKey: view.project,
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
