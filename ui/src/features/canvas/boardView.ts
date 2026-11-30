/**
 * CAD-2913: Canvas tab view models and pure queue/stat helpers for `project`
 * and `issue` drawers. No React so the unit tests load it directly.
 */
import type { ResourceState } from "../../lib/cache";
import type { IssueCard, IssueDetail, MilestoneRow, Project } from "../../lib/types";
import type { ArtifactKind } from "./canvasStore";
import {
  ARTIFACT_REF_ID,
  ISSUE_REF_ID,
  ISSUE_REF_TABS,
  PROJECT_REF_FILTERS,
  PROJECT_REF_KEY,
  PROJECT_REF_SECTIONS,
  type IssueRefTab,
  type ProjectRefFilter,
  type ProjectRefSection,
} from "../home/chatCards";

export interface ProjectViewRef {
  project: string;
  title: string;
  section: ProjectRefSection;
  filter: ProjectRefFilter;
  issueId: string | null;
}

export interface IssueViewRef {
  issue: string;
  project: string | null;
  title: string;
  tab: IssueRefTab;
  trayArtifactId: string | null;
}

export const projectViewId = (project: string): string => `project:${project}`;
export const issueViewId = (issue: string): string => `issue:${issue}`;

export function normalizeProjectView(input: {
  project: string;
  title?: string;
  section?: ProjectRefSection;
  filter?: ProjectRefFilter;
  issueId?: string | null;
}): ProjectViewRef | null {
  const project = input.project.trim();
  if (!PROJECT_REF_KEY.test(project)) return null;
  const title = input.title?.trim() ? input.title.trim().slice(0, 120) : project;
  const section: ProjectRefSection =
    input.section && (PROJECT_REF_SECTIONS as readonly string[]).includes(input.section)
      ? input.section
      : "overview";
  const filter: ProjectRefFilter =
    input.filter && (PROJECT_REF_FILTERS as readonly string[]).includes(input.filter)
      ? input.filter
      : "all";
  const issueId =
    typeof input.issueId === "string" && ISSUE_REF_ID.test(input.issueId) ? input.issueId : null;
  return { project, title, section, filter, issueId };
}

export function normalizeIssueView(input: {
  issue: string;
  project?: string | null;
  title?: string;
  tab?: IssueRefTab;
  trayArtifactId?: string | null;
}): IssueViewRef | null {
  const issue = input.issue.trim();
  if (!ISSUE_REF_ID.test(issue)) return null;
  const project =
    typeof input.project === "string" && PROJECT_REF_KEY.test(input.project.trim())
      ? input.project.trim()
      : null;
  const title = input.title?.trim() ? input.title.trim().slice(0, 200) : issue;
  const tab: IssueRefTab =
    input.tab && (ISSUE_REF_TABS as readonly string[]).includes(input.tab)
      ? input.tab
      : "overview";
  const trayArtifactId =
    typeof input.trayArtifactId === "string" && ARTIFACT_REF_ID.test(input.trayArtifactId)
      ? input.trayArtifactId
      : null;
  return {
    issue,
    project,
    title,
    tab,
    trayArtifactId,
  };
}

export function isIssueBlocked(issue: Pick<IssueCard, "blocked" | "blocked_by">): boolean {
  return Boolean(issue.blocked) || (Array.isArray(issue.blocked_by) && issue.blocked_by.length > 0);
}

export function filterProjectIssues(
  issues: readonly IssueCard[],
  project: string,
  filter: ProjectRefFilter,
): IssueCard[] {
  const scoped = issues.filter((issue) => issue.project === project && issue.status !== "dropped");
  switch (filter) {
    case "all":
      return scoped;
    case "blocked":
      return scoped.filter((issue) => isIssueBlocked(issue));
    case "review":
      return scoped.filter((issue) => issue.status === "review");
    case "p1":
      return scoped.filter((issue) => issue.priority === "P0" || issue.priority === "P1");
  }
}

export interface QueueStepResult {
  index: number;
  total: number;
  nextId: string | null;
  prevId: string | null;
}

export function stepQueueIssue(
  queue: readonly IssueCard[],
  currentId: string,
): QueueStepResult {
  const total = queue.length;
  if (total === 0) return { index: 0, total: 0, nextId: null, prevId: null };
  const idx = queue.findIndex((issue) => issue.id === currentId);
  if (idx < 0) return { index: 0, total, nextId: queue[0]!.id, prevId: null };
  return {
    index: idx + 1,
    total,
    prevId: idx > 0 ? queue[idx - 1]!.id : null,
    nextId: idx + 1 < total ? queue[idx + 1]!.id : null,
  };
}

export type ProjectHealthSummary = "healthy" | "at_risk" | "blocked";

export interface ProjectStats {
  total: number;
  done: number;
  open: number;
  doing: number;
  review: number;
  blocked: number;
  progressPct: number;
  health: ProjectHealthSummary;
}

export function projectStats(issues: readonly IssueCard[], project: string): ProjectStats {
  const scoped = issues.filter((issue) => issue.project === project && issue.status !== "dropped");
  const total = scoped.length;
  let done = 0;
  let open = 0;
  let doing = 0;
  let review = 0;
  let blocked = 0;
  for (const issue of scoped) {
    if (isIssueBlocked(issue)) blocked += 1;
    if (issue.status === "done") done += 1;
    else {
      open += 1;
      if (issue.status === "doing") doing += 1;
      if (issue.status === "review") review += 1;
    }
  }
  const progressPct = total > 0 ? Math.round((done / total) * 100) : 0;
  const health: ProjectHealthSummary =
    blocked > 0 ? "blocked" : total > 0 && review > 0 && doing === 0 ? "at_risk" : "healthy";
  return { total, done, open, doing, review, blocked, progressPct, health };
}

export type ResourceAccess = "checking" | "ok" | "denied" | "missing";
export type RestrictedAccess = "denied" | "missing" | null;
export type CardAccessPlace = "showing" | "closed";
export type CardAccessState = CardAccessPlace | "checking" | "denied" | "missing";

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

export function cardAccessState(access: ResourceAccess, place: CardAccessPlace): CardAccessState {
  if (access === "denied") return "denied";
  if (access === "missing") return "missing";
  if (access === "checking") return "checking";
  return place;
}

export function resolveProjectAccess(
  projectKey: string,
  projectsState: ResourceState<Project[]>,
  milestonesState?: ResourceState<MilestoneRow[]> | null,
): { projectRow: Project | null; access: ResourceAccess; restricted: RestrictedAccess } {
  const projectRow = projectsState.data?.find((p) => p.key === projectKey) ?? null;
  const projectsLoaded =
    projectsState.status === "ok" ||
    projectsState.status === "empty" ||
    projectsState.status === "stale";
  const policyErr =
    classifyProjectError(projectsState.error, projectsState.discarded) ??
    classifyProjectError(milestonesState?.error, milestonesState?.discarded);

  const access: ResourceAccess =
    policyErr === "denied"
      ? "denied"
      : projectRow !== null
        ? "ok"
        : policyErr === "missing" || projectsLoaded || projectsState.status === "failed"
          ? "missing"
          : "checking";

  const restricted: RestrictedAccess =
    access === "denied" ? "denied" : access === "missing" ? "missing" : null;
  return { projectRow, access, restricted };
}

export function resolveIssueAccess(
  issueId: string,
  issueState: ResourceState<IssueDetail>,
): { detail: IssueDetail | null; access: ResourceAccess; restricted: RestrictedAccess } {
  const detail = issueState.data?.id === issueId ? issueState.data : null;
  const errKind = classifyProjectError(issueState.error, issueState.discarded);
  const access: ResourceAccess =
    errKind === "denied"
      ? "denied"
      : errKind === "missing"
        ? "missing"
        : detail !== null
          ? "ok"
          : issueState.status === "failed"
            ? "missing"
            : "checking";
  const restricted: RestrictedAccess =
    access === "denied" ? "denied" : access === "missing" ? "missing" : null;
  return { detail, access, restricted };
}

export type IssueCanvasTab = "details" | "activity";

export function normalizeIssueCanvasTab(tab: IssueRefTab): IssueCanvasTab {
  return tab === "activity" ? "activity" : "details";
}

export function resolveTrayArtifactLabel(
  detail: IssueDetail | null,
  artifactId: string,
): string {
  for (const row of detail?.local_assignment?.assignments ?? []) {
    if (
      row.deliverable?.type === "artifact" &&
      row.deliverable.ref === artifactId &&
      row.deliverable.title?.trim()
    ) {
      return row.deliverable.title.trim();
    }
  }
  const matched = (detail?.artifacts ?? []).find((item) => item.name.includes(artifactId));
  if (matched) {
    const cleaned = matched.name
      .replace(/^hosted:/, "")
      .replace(`--${artifactId}`, "")
      .replace(`-${artifactId}`, "")
      .replace(artifactId, "")
      .replace(/--+/g, "-")
      .replace(/^-|-$/g, "")
      .trim();
    if (cleaned) return cleaned;
  }
  return artifactId;
}

export function detectTrayArtifactKind(mime: string, label = ""): ArtifactKind {
  const lowMime = mime.toLowerCase();
  const lowLabel = label.toLowerCase();
  if (lowMime.includes("pdf") || lowLabel.endsWith(".pdf")) return "pdf";
  if (lowMime.includes("html") || lowLabel.endsWith(".html") || lowLabel.endsWith(".htm")) return "html";
  if (lowMime.includes("csv") || lowLabel.endsWith(".csv")) return "csv";
  if (lowMime.startsWith("image/") || /\.(png|jpe?g|gif|webp)$/.test(lowLabel)) return "image";
  return "md";
}

export interface IssueArtifactLink {
  id: string;
  label: string;
  kind: ArtifactKind;
  size?: number;
  rawName?: string;
}

export function extractIssueArtifactLinks(
  detail: IssueDetail | null,
  extraArtifactId?: string | null,
): IssueArtifactLink[] {
  const ids = new Set<string>();
  const addId = (candidate: unknown) => {
    if (typeof candidate === "string" && ARTIFACT_REF_ID.test(candidate)) {
      ids.add(candidate);
    }
  };
  addId(extraArtifactId);
  for (const row of detail?.local_assignment?.assignments ?? []) {
    if (row.deliverable?.type === "artifact") addId(row.deliverable.ref);
  }
  for (const file of detail?.artifacts ?? []) {
    const matches = file.name.match(/\bart-[A-Za-z0-9]+\b/g) ?? [];
    for (const m of matches) addId(m);
  }
  const bodyMatches = (detail?.body ?? "").match(/\bart-[A-Za-z0-9]+\b/g) ?? [];
  for (const m of bodyMatches) addId(m);

  return [...ids].map((id) => {
    const label = resolveTrayArtifactLabel(detail, id);
    const matched = (detail?.artifacts ?? []).find((file) => file.name.includes(id));
    return {
      id,
      label,
      kind: detectTrayArtifactKind("", label),
      ...(matched ? { size: matched.size, rawName: matched.name } : {}),
    };
  });
}
