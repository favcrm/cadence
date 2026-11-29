import { useMemo } from "react";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import { filterProjectIssues, projectStats, projectViewId } from "../canvas/boardView";
import { openProjectView, useCanvas } from "../canvas/canvasStore";
import { parseProjectRef, plainText, type ProjectCardModel } from "./chatCards";
import type { ThreadEntry } from "./thread";

export type ProjectPlace = "showing" | "closed";
export type ProjectCardState = ProjectPlace | "checking" | "denied" | "missing";

const DENIED_ERR = /\b(401|403)\b|unauthori[sz]ed|forbidden|no access|access denied/i;
const MISSING_ERR = /\b404\b|not found|does not exist/i;

export function classifyProjectError(
  error: string | null | undefined,
  discarded?: boolean,
): "denied" | "missing" | null {
  if (error) {
    if (DENIED_ERR.test(error)) return "denied";
    if (MISSING_ERR.test(error)) return "missing";
  }
  if (discarded) return "denied";
  return null;
}

export function projectCardState(
  access: "checking" | "ok" | "denied" | "missing",
  place: ProjectPlace,
): ProjectCardState {
  if (access === "denied") return "denied";
  if (access === "missing") return "missing";
  if (access === "checking") return "checking";
  return place;
}

/**
 * CAD-2913: Host `project_ref` card in chat. Reference-only & navigation-only:
 * reads live board stores under the viewer's own session and opens the Project
 * inside the Cadence Canvas (with optional section/filter/drill-in issue).
 */
export function ProjectCard({
  entry,
  density = "full",
}: {
  entry: ThreadEntry;
  density?: CardDensity;
}) {
  const model = parseProjectRef(entry);
  if (!model) {
    return (
      <p className="text-micro text-ink-500 break-words chatcard-line" data-kind="project_ref">
        · {plainText(entry.text, 500)}
      </p>
    );
  }
  return <ProjectCardLoaded model={model} density={density} />;
}

function ProjectCardLoaded({
  model,
  density,
}: {
  model: ProjectCardModel;
  density: CardDensity;
}) {
  const t = useTranslate();
  const canvas = useCanvas();

  const projectsState = useQuery(resources.projects);
  const issuesState = useQuery(resources.issues);
  const milestonesState = useQuery(resources.milestones(model.project));

  const stats = useMemo(
    () => projectStats(issuesState.data ?? [], model.project),
    [issuesState.data, model.project],
  );
  const blockedQueue = useMemo(
    () => filterProjectIssues(issuesState.data ?? [], model.project, "blocked"),
    [issuesState.data, model.project],
  );

  const projectRow = projectsState.data?.find((p) => p.key === model.project) ?? null;
  const projectsLoaded =
    projectsState.status === "ok" ||
    projectsState.status === "empty" ||
    projectsState.status === "stale";
  const policyErr =
    classifyProjectError(projectsState.error, projectsState.discarded) ??
    classifyProjectError(milestonesState.error, milestonesState.discarded);

  const access: "checking" | "ok" | "denied" | "missing" =
    policyErr === "denied"
      ? "denied"
      : projectRow !== null
        ? "ok"
        : policyErr === "missing"
          ? "missing"
          : projectsLoaded
            ? "missing"
            : projectsState.status === "failed"
              ? "missing"
              : "checking";

  const tabId = projectViewId(model.project);
  const place: ProjectPlace = canvas.open && canvas.active === tabId ? "showing" : "closed";
  const state = projectCardState(access, place);
  const displayTitle = projectRow?.name?.trim() || model.title;

  const status: CardStatus | undefined =
    state === "showing"
      ? { text: t("Focused in canvas"), tone: "ok" }
      : state === "denied"
        ? { text: t("No access"), tone: "warn" }
        : state === "missing"
          ? { text: t("Not found"), tone: "muted" }
          : undefined;

  const healthLabel =
    stats?.health === "blocked"
      ? t("Blocked")
      : stats?.health === "at_risk"
        ? t("At risk")
        : t("Healthy");
  const healthTone =
    stats?.health === "blocked"
      ? "fail"
      : stats?.health === "at_risk"
        ? "warn"
        : "ok";

  const activeMilestone =
    (milestonesState.data ?? []).find((m) => m.status === "active") ??
    (milestonesState.data ?? [])[0] ??
    null;

  const restricted = state === "denied" || state === "missing";

  return (
    <TurnCard
      kind="project"
      className="card chatcard projcard"
      bodyClassName="chatcard-body"
      density={density}
      data-kind="project_ref"
      data-project={model.project}
      data-card-state={state}
      label={t("Project card")}
      icon={
        <span className="projcard-initial" aria-hidden>
          {(Array.from(displayTitle)[0] ?? "P").toUpperCase()}
        </span>
      }
      kindLabel={t("Project")}
      subject={
        <span className="projcard-title" title={displayTitle}>
          {displayTitle}
        </span>
      }
      status={status}
      footer={
        restricted || state === "showing" ? null : (
          <div className="flex flex-wrap items-center gap-2">
            {access === "ok" && stats && stats.blocked > 0 ? (
              <button
                type="button"
                className="btn btn-ghost"
                data-project-triage
                onClick={() =>
                  openProjectView({
                    project: model.project,
                    title: displayTitle,
                    section: "issues",
                    filter: "blocked",
                    issueId: blockedQueue[0]?.id ?? null,
                  })
                }
              >
                {t("Triage blocked")}
              </button>
            ) : null}
            <button
              type="button"
              className="btn btn-primary"
              data-project-open
              onClick={() =>
                openProjectView({
                  project: model.project,
                  title: displayTitle,
                  ...(model.section ? { section: model.section } : {}),
                  ...(model.filter ? { filter: model.filter } : {}),
                  ...(model.issueId ? { issueId: model.issueId } : {}),
                })
              }
            >
              {t("Open in canvas")}
            </button>
          </div>
        )
      }
    >
      {restricted ? (
        <p className="text-label text-ink-400 m-0" data-project-restricted>
          {state === "denied"
            ? t("You do not have permission to view this project.")
            : t("This project is unavailable or archived.")}
        </p>
      ) : (
        <div className="projcard-metrics">
          <div className="projcard-headmeta">
            <span className="projcard-key num">{projectRow?.prefix ?? model.project.toUpperCase()}</span>
            {stats && stats.total > 0 ? (
              <>
                <span className={`projcard-health projcard-health-${healthTone}`}>{healthLabel}</span>
                <span className="num text-micro text-ink-400">
                  {stats.done}/{stats.total} {t("done")} ({stats.progressPct}%)
                </span>
              </>
            ) : null}
          </div>
          {stats && stats.total > 0 ? (
            <>
              <div className="projcard-bar" aria-hidden="true">
                <span className="projcard-bar-fill" style={{ width: `${stats.progressPct}%` }} />
              </div>
              <div className="projcard-counts num">
                <span>
                  {t("Open")} {stats.open}
                </span>
                <span>
                  {t("Doing")} {stats.doing}
                </span>
                <span>
                  {t("Review")} {stats.review}
                </span>
                {stats.blocked > 0 ? (
                  <span className="text-fail">
                    {t("Blocked")} {stats.blocked}
                  </span>
                ) : null}
              </div>
            </>
          ) : null}
          {activeMilestone ? (
            <p className="projcard-milestone text-micro text-ink-300 m-0">
              {t("Milestone")}: {activeMilestone.title ?? activeMilestone.id}
            </p>
          ) : null}
        </div>
      )}
    </TurnCard>
  );
}
