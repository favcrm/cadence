import type {
  CardAgent,
  IssueAssignmentRow,
  IssueDetail,
  IssueHistoryEntry,
  Ref,
  TaskReport,
} from "../../lib/types";
import type { StagedWrite } from "../decisions/stagedWrite";

/** Tabs on `/projects/<project>/issues/<id>`. `overview` is the bare path. */
export type IssueTab = "overview" | "approve" | "activity" | "conversation" | "pr" | "evidence";

const TABS: IssueTab[] = ["overview", "approve", "activity", "conversation", "pr", "evidence"];

export function parseIssueTab(value: string | null): IssueTab {
  return TABS.includes(value as IssueTab) ? (value as IssueTab) : "overview";
}

export function issuePath(project: string, id: string, tab: IssueTab = "overview"): string {
  const base = `/projects/${encodeURIComponent(project)}/issues/${encodeURIComponent(id)}`;
  return tab === "overview" ? base : `${base}?tab=${tab}`;
}

/** Highlight Projects while an issue page is open. Issues stay under Projects. */
export function navMatches(screen: string, item: string): boolean {
  if (screen === item) return true;
  return screen === "issue" && item === "projects";
}

/**
 * Issue ids the focus and 30s poll must refetch. The peek is `openId`.
 * An issue page clears that, so the id on screen has to be named too or
 * lane state, activity, and evidence stay stale while the stream is down.
 * The same ids refetch `GET /lane`: a fence does not change `issue.md`.
 */
export function refreshIssueIds(openId: string | null, pageId: string | null): string[] {
  const ids: string[] = [];
  if (openId) ids.push(openId);
  if (pageId && pageId !== openId) ids.push(pageId);
  return ids;
}

/**
 * Stream resources that must also refetch the lane. `detail.rev` is the
 * `issue.md` hash, so an agents, jobs, or issue frame has to name the
 * lane store or the card keeps the last state.
 */
export function laneFollowsStream(resources: readonly string[]): boolean {
  return resources.some((name) => name === "issue" || name === "agents" || name === "jobs");
}

/**
 * The fenced banner matches LaneCard's Unfence, which is only
 * `lane.state === "fenced"`. `classify_lane` returns `shipped` before
 * `fenced`, so an agent row is not the source.
 */
export function laneFenceBanner(state: string | null | undefined): boolean {
  return state === "fenced";
}

export interface ShownLink {
  label: string;
  id: string;
  title?: string;
  status?: string;
  missing: boolean;
  /** Kind `DELETE /links` accepts. Null for inverse rows (child, blocks, dup, incoming relates). */
  unlinkKind: string | null;
}

/**
 * Every link the detail carries. Unlink only the kinds this issue writes;
 * when `localRelates` is supplied, incoming symmetric `relates` rows carry
 * `unlinkKind: null` so the UI never offers a broken Unlink on another card's link.
 */
export function shownLinks(
  links: IssueDetail["links"] | null | undefined,
  localRelates?: readonly string[] | null,
): ShownLink[] {
  if (!links) return [];
  const rows: ShownLink[] = [];
  const localSet = localRelates ? new Set(localRelates) : null;
  const one = (
    label: string,
    ref: { id: string; title?: string; status?: string; missing: boolean } | undefined,
    unlinkKind: string | null,
  ) => {
    if (!ref) return;
    rows.push({
      label,
      id: ref.id,
      title: ref.title,
      ...(ref.status ? { status: ref.status } : {}),
      missing: ref.missing,
      unlinkKind,
    });
  };
  const many = (
    label: string,
    refs: { id: string; title?: string; status?: string; missing: boolean }[] | undefined,
    unlinkKind: string | null,
  ) => {
    for (const ref of refs ?? []) one(label, ref, unlinkKind);
  };
  one("Parent", links.parent, "parent");
  many("Child", links.children, null);
  many("Blocked by", links.blocked_by, "blocked_by");
  many("Blocks", links.blocks, null);
  for (const ref of links.relates ?? []) {
    one("Related", ref, localSet === null || localSet.has(ref.id) ? "relates" : null);
  }
  one("Dup of", links.duplicate_of, "duplicate_of");
  many("Dup", links.duplicates, null);
  return rows;
}

export interface AcceptanceItem {
  text: string;
  checked: boolean;
}

function markdownLine(line: string): string | null {
  let indent = 0;
  while (indent < line.length && line[indent] === " ") indent += 1;
  return indent <= 3 ? line.slice(indent) : null;
}

function heading(line: string): { level: number; title: string } | null {
  const text = markdownLine(line);
  if (!text || !text.startsWith("#")) return null;
  let level = 0;
  while (level < text.length && text[level] === "#") level += 1;
  if (level < 1 || level > 6) return null;
  const rest = text.slice(level);
  if (rest.length > 0 && !/\s/.test(rest[0])) return null;
  let title = rest.trim().replace(/\s+#+\s*$/, "");
  title = title.trim();
  return title ? { level, title } : null;
}

function fenceMarker(line: string): { marker: string; count: number } | null {
  const text = markdownLine(line);
  if (!text) return null;
  const marker = text[0];
  if (marker !== "`" && marker !== "~") return null;
  let count = 0;
  while (count < text.length && text[count] === marker) count += 1;
  return count >= 3 ? { marker, count } : null;
}

function isClosingFence(line: string, marker: string, count: number): boolean {
  const text = markdownLine(line);
  if (!text || !text.startsWith(marker)) return false;
  let n = 0;
  while (n < text.length && text[n] === marker) n += 1;
  if (n < count) return false;
  return /^[\s]*$/.test(text.slice(n));
}

function checkboxItem(line: string): AcceptanceItem | null {
  const text = markdownLine(line);
  if (!text?.startsWith("- [")) return null;
  const mark = text[3];
  if (text[4] !== "]") return null;
  const checked = mark === "x" || mark === "X";
  if (!checked && mark !== " ") return null;
  const suffix = text.slice(5);
  if (suffix.length > 0 && !/\s/.test(suffix[0])) return null;
  const body = suffix.trim();
  return body ? { text: body, checked } : null;
}

function findAcceptanceSection(
  lines: readonly string[],
): { headingLine: number; start: number; end: number } | null {
  const sections: { headingLine: number; start: number; end: number }[] = [];
  let current: number | null = null;
  let fence: { marker: string; count: number } | null = null;
  for (let i = 0; i < lines.length; i++) {
    const marker = fenceMarker(lines[i]);
    if (marker) {
      if (fence && fence.marker === marker.marker && isClosingFence(lines[i], fence.marker, fence.count)) fence = null;
      else if (!fence) fence = marker;
      continue;
    }
    if (fence) continue;
    const h = heading(lines[i]);
    if (!h || h.level > 2) continue;
    if (current !== null) {
      sections[current].end = i;
      current = null;
    }
    if (h.level === 2 && h.title.toLowerCase() === "acceptance") {
      sections.push({ headingLine: i, start: i + 1, end: lines.length });
      current = sections.length - 1;
    }
  }
  return sections.length === 1 ? sections[0] : null;
}

function scanAcceptanceSlice(slice: readonly string[]): { items: AcceptanceItem[]; keptLines: string[] } {
  const items: AcceptanceItem[] = [];
  const keptLines: string[] = [];
  let open: { marker: string; count: number } | null = null;
  for (const line of slice) {
    const marker = fenceMarker(line);
    if (marker) {
      if (open && open.marker === marker.marker && isClosingFence(line, open.marker, open.count)) {
        open = null;
      } else if (!open) open = marker;
      keptLines.push(line);
      continue;
    }
    if (open) {
      keptLines.push(line);
      continue;
    }
    const item = checkboxItem(line);
    if (item) items.push(item);
    else keptLines.push(line);
  }
  return { items, keptLines };
}

/**
 * Checkboxes under the single level-two `Acceptance` heading.
 * A duplicate heading, a fence, or an empty stub (`- [ ]`) is not an item.
 * Mirrors `acceptance_items` in `src/issue/parse.rs`.
 */
export function acceptanceItems(body: string): AcceptanceItem[] {
  const lines = body.split(/\r?\n/);
  const section = findAcceptanceSection(lines);
  if (!section) return [];
  return scanAcceptanceSlice(lines.slice(section.start, section.end)).items;
}

/**
 * Split the markdown body into the prose brief and extracted `## Acceptance` items.
 * Preserves non-checkbox prose and fenced blocks inside `## Acceptance`, and strips
 * a redundant leading title when `title` is supplied.
 */
export function splitBriefAndAcceptance(
  body: string,
  title?: string,
): { brief: string; items: AcceptanceItem[] } {
  const withTitle = (raw: string) => (title ? stripDuplicateLeadTitle(raw, title) : raw).trim();
  const lines = body.split(/\r?\n/);
  const section = findAcceptanceSection(lines);
  if (!section) {
    return { brief: withTitle(body), items: [] };
  }
  const { items, keptLines } = scanAcceptanceSlice(lines.slice(section.start, section.end));
  if (items.length === 0) {
    return { brief: withTitle(body), items: [] };
  }
  const hasKeptContent = keptLines.some((line) => line.trim() !== "");
  const before = lines.slice(0, section.headingLine);
  const after = lines.slice(section.end);
  const merged = hasKeptContent
    ? [...before, lines[section.headingLine], ...keptLines, ...after]
    : [...before, ...after];
  const collapsed = merged.join("\n").replace(/\n{3,}/g, "\n\n");
  return { brief: withTitle(collapsed), items };
}

export const NO_ACCEPTANCE =
  "This issue has no acceptance checklist. Kick off stays blocked until at least one check exists.";

/** Why Kick off cannot run. Null when the dialog may open. */
export function kickoffBlock(items: AcceptanceItem[], writeBlock: string | null): string | null {
  if (items.length === 0) return NO_ACCEPTANCE;
  return writeBlock;
}

export interface PrRef {
  label: string;
  href: string | null;
}

export function prRef(refs: Ref[]): PrRef | null {
  const ref = refs.find((r) => r.kind === "pr");
  if (!ref) return null;
  const fromUrl = ref.url?.match(/\/pull\/(\d+)/);
  const label = ref.label ?? (fromUrl ? `PR #${fromUrl[1]}` : "PR");
  return { label, href: ref.url ?? null };
}

export function prNumberBadge(pr: PrRef | null): string | undefined {
  if (!pr) return undefined;
  const fromUrl = pr.href?.match(/\/pull\/(\d+)/);
  if (fromUrl) return `#${fromUrl[1]}`;
  const fromLabel = pr.label.match(/#(\d+)/);
  return fromLabel ? `#${fromLabel[1]}` : undefined;
}

/** First plain line of the body, for the peek. Titles and this line render as text. */
export function peekSummary(body: string): string {
  for (const raw of body.split(/\r?\n/)) {
    if (heading(raw)) continue;
    const line = raw.replace(/^[-*+]\s+(\[[ xX]\]\s+)?/, "").trim();
    if (!line || line.startsWith("```") || line.startsWith("~~~")) continue;
    return line.length > 180 ? `${line.slice(0, 177)}…` : line;
  }
  return "Open the issue to read the goal and kick off a lane.";
}

export interface KickoffBody {
  group: string;
  provider: string;
  model?: string;
  effort?: string;
  /** Dispatch to an existing seat; the seat keeps its model/effort. */
  alias?: string;
  note?: string;
}

/** `POST /api/issues/<id>/kickoff`. */
export function kickoffRequest(id: string, body: KickoffBody): { path: string; body: KickoffBody } {
  const note = body.note?.trim();
  return {
    path: `/api/issues/${encodeURIComponent(id)}/kickoff`,
    body: {
      group: body.group,
      provider: body.provider,
      ...(body.alias ? { alias: body.alias } : {}),
      ...(body.model ? { model: body.model } : {}),
      ...(body.effort ? { effort: body.effort } : {}),
      ...(note ? { note } : {}),
    },
  };
}

export function briefPreview(id: string, title: string, body: string, note: string): string {
  const extra = note.trim();
  return `${id} — ${title}\n\n${body.trim()}\n\n— note —\n${extra || "No extra note."}`;
}

export interface TimelineRow {
  title: string;
  detail: string;
  at: string | null;
  tone: "done" | "now" | "warn" | "wait";
  /** Comment and report bodies go through the markdown renderer. Everything else is text. */
  markdown: boolean;
}

function reportTone(report: TaskReport): "done" | "warn" {
  const kind = (report.kind ?? "").toLowerCase();
  return kind.includes("revise") || kind.includes("fail") ? "warn" : "done";
}

function timeKey(at: string | null): number {
  if (!at) return Number.NEGATIVE_INFINITY;
  const n = Date.parse(at);
  return Number.isNaN(n) ? Number.NEGATIVE_INFINITY : n;
}

/**
 * Real comments, tracker history, and reports, newest dated updates first.
 * An issue with none of those is an empty timeline.
 */
export function timelineRows(detail: IssueDetail, history: IssueHistoryEntry[]): TimelineRow[] {
  const events: TimelineRow[] = [];
  for (const item of detail.activity) {
    if (item.kind === "comment") {
      events.push({
        title: item.author ?? "comment",
        detail: item.body ?? "",
        at: item.at,
        tone: "done",
        markdown: true,
      });
    } else if (item.kind === "note") {
      events.push({
        title: item.note_kind ?? "note",
        detail: item.title ?? item.name ?? "",
        at: item.at,
        tone: "done",
        markdown: false,
      });
    } else {
      events.push({
        title: "Commit",
        detail: `${item.commit ?? ""} ${item.subject ?? ""}`.trim(),
        at: item.at,
        tone: "done",
        markdown: false,
      });
    }
  }
  for (const entry of history) {
    if (entry.kind === "comment") continue;
    events.push({
      title: entry.kind,
      detail: entry.summary,
      at: entry.at,
      tone: "done",
      markdown: false,
    });
  }
  for (const report of detail.reports ?? []) {
    events.push({
      title: `Report ${report.agent ?? report.name}`,
      detail: report.body ?? report.kind ?? "report",
      at: report.at ?? null,
      tone: reportTone(report),
      markdown: Boolean(report.body),
    });
  }
  events.sort((a, b) => {
    const left = timeKey(a.at), right = timeKey(b.at);
    return left === right ? 0 : left > right ? -1 : 1;
  });
  return events;
}

/**
 * The reports the overview reads, newest-dated first. Verdicts are an
 * independent revision-bound review (CAD-431), not the worker's own
 * statement, so `latest` skips them; `questions` are unanswered.
 */
export interface ReportView {
  /** Newest worker report, or null. Operator answers are not results. */
  latest: TaskReport | null;
  /** Newest daemon-filed revision-bound verdict, or null. */
  verdict: TaskReport | null;
  /** Question reports nobody answered yet. */
  questions: TaskReport[];
}

export function reportView(reports: readonly TaskReport[]): ReportView {
  const workers = reports.filter((r) =>
    r.kind === "done" || r.kind === "blocked" || r.kind === "question" || r.error,
  );
  const verdicts = reports.filter((r) => r.kind === "verdict");
  return {
    latest: workers.length
      ? workers.reduce((a, b) => timeKey(b.at ?? null) > timeKey(a.at ?? null) ? b : a)
      : null,
    verdict: verdicts.length
      ? verdicts.reduce((a, b) => timeKey(b.at ?? null) > timeKey(a.at ?? null) ? b : a)
      : null,
    questions: reports.filter((r) => r.kind === "question" && r.open === true),
  };
}

/**
 * Matching report heads resolve report-time ambiguity, not independently
 * recorded newer commits. Missing revision proof leaves coverage uncertain.
 */
export function verdictStale(verdict: TaskReport, detail: IssueDetail): boolean {
  const newer = reportView(detail.reports ?? []).latest;
  const at = timeKey(verdict.at ?? null);
  if (at !== Number.NEGATIVE_INFINITY &&
      (detail.commits ?? []).some((c) => c.sha !== verdict.sha && timeKey(c.at) > at)) return true;
  if (newer?.sha && verdict.sha) return newer.sha !== verdict.sha;
  return at !== Number.NEGATIVE_INFINITY && !!newer && timeKey(newer.at ?? null) > at;
}

export interface MergeState {
  /** "done" merges exist on the default branch, "warn" is a recorded
   *  not-on-default, "wait" means nothing verifiable yet. */
  tone: "done" | "warn" | "wait";
  /** Which recorded signal decided the row — the view translates it. */
  kind: "merged" | "not_default" | "unknown" | "pr_linked" | "none";
  /** Commits reachable from the default branch. */
  count: number;
  /** Repos the commit scan could not read (`repo (reason)`). */
  skipped: string[];
}

/**
 * Merge state from what the board can actually see. A linked PR is a
 * link, never a merge claim; `IssueCommit.on_default` is the only
 * merge signal — `true` counts, `false` is a recorded miss, `null` is
 * unknown.
 */
export function mergeState(detail: IssueDetail, pr: PrRef | null): MergeState {
  const commits = detail.commits ?? [];
  const count = commits.filter((c) => c.on_default === true).length;
  const recordedMiss = commits.some((c) => c.on_default === false);
  const skipped = (detail.commits_skipped ?? []).map(
    (s) => `${s.repo} (${s.reason})`,
  );
  if (count > 0) return { tone: "done", kind: "merged", count, skipped };
  if (recordedMiss) return { tone: "warn", kind: "not_default", count, skipped };
  if (commits.length > 0) return { tone: "wait", kind: "unknown", count, skipped };
  if (pr) return { tone: "wait", kind: "pr_linked", count, skipped };
  return { tone: "wait", kind: "none", count, skipped };
}

/** Deployment refs only prove intent to record one — no deploy signal exists. */
export function deployRefs(refs: Ref[]): Ref[] {
  return refs.filter((r) => /deploy|release/i.test(r.kind));
}

/**
 * Deduplicate `detail.refs`: exact matching URLs collapse to a single entry
 * (preserving the richer label), and path/note refs deduplicate by kind + path/label.
 */
export function dedupRefs(refs: readonly Ref[] | null | undefined): Ref[] {
  if (!refs || refs.length === 0) return [];
  const out: Ref[] = [];
  const urlIndex = new Map<string, number>();
  const keySeen = new Set<string>();
  for (const ref of refs) {
    const cleanUrl = ref.url?.trim() || "";
    if (cleanUrl) {
      const idx = urlIndex.get(cleanUrl);
      if (idx !== undefined) {
        if (!out[idx].label && ref.label) {
          out[idx] = { ...out[idx], label: ref.label };
        }
        continue;
      }
      urlIndex.set(cleanUrl, out.length);
      out.push(ref);
      continue;
    }
    const cleanKey = `${ref.kind}::${(ref.path ?? ref.label ?? "").trim()}`;
    if (cleanKey !== `${ref.kind}::` && keySeen.has(cleanKey)) continue;
    keySeen.add(cleanKey);
    out.push(ref);
  }
  return out;
}

/** Non-PR deduplicated refs (URLs, notes, deploy/other links) shown in Files & Links. */
export function nonPrDedupRefs(refs: readonly Ref[] | null | undefined): Ref[] {
  return dedupRefs(refs).filter((r) => r.kind !== "pr");
}

const VERDICT_NOTE_RE = /(?:verdict|review|standards|spec)/i;
const CI_URL_RE = /(?:github\.com\/[^/]+\/[^/]+\/actions\/runs\/|checks-run)/i;

/** Linked note refs that capture review/verdict notes for PrPanel. */
export function verdictNoteRefs(refs: readonly Ref[] | null | undefined): Ref[] {
  return dedupRefs(refs).filter(
    (r) =>
      r.kind === "note" &&
      (VERDICT_NOTE_RE.test(r.label ?? "") || VERDICT_NOTE_RE.test(r.path ?? "")),
  );
}

/** Deduplicated CI workflow run URLs stored as `url` refs on the issue. */
export function ciRunUrlRefs(refs: readonly Ref[] | null | undefined): Ref[] {
  return dedupRefs(refs).filter(
    (r) =>
      r.kind === "url" &&
      Boolean(r.url) &&
      (CI_URL_RE.test(r.url ?? "") || /\b(ci|workflow|check run)\b/i.test(r.label ?? "")),
  );
}

/**
 * Strip a redundant leading title line from `detail.body` when it duplicates the
 * page H1 title (plain line or `#`/`##` heading matching `title.trim()`).
 */
export function stripDuplicateLeadTitle(body: string, title: string): string {
  const cleanTitle = title.trim().toLowerCase();
  if (!body || !cleanTitle) return body;
  const lines = body.split(/\r?\n/);
  let firstIdx = 0;
  while (firstIdx < lines.length && lines[firstIdx].trim() === "") {
    firstIdx += 1;
  }
  if (firstIdx >= lines.length) return body;
  const firstRaw = lines[firstIdx].trim();
  const h = heading(firstRaw);
  const candidate = (h ? h.title : firstRaw)
    .replace(/^(?:\*{1,2}|_{1,2})(.+?)(?:\*{1,2}|_{1,2})$/, "$1")
    .trim()
    .toLowerCase();
  if (candidate !== cleanTitle) return body;
  let nextIdx = firstIdx + 1;
  while (nextIdx < lines.length && lines[nextIdx].trim() === "") {
    nextIdx += 1;
  }
  return lines.slice(nextIdx).join("\n");
}

/** True when `/history` fails only because the backend does not support history (HTTP 501). */
export function isHistoryUnsupportedError(error: unknown): boolean {
  if (!error) return false;
  if (typeof error === "string") {
    return /(?:\b501\b|not[_\s-]?implemented|unsupported)/i.test(error);
  }
  if (typeof error !== "object") return false;
  const rec = error as { status?: unknown; code?: unknown; message?: unknown };
  if (rec.status === 501) return true;
  if (typeof rec.code === "string" && rec.code === "not_implemented") return true;
  if (typeof rec.message === "string" && /(?:\b501\b|not[_\s-]?implemented|unsupported)/i.test(rec.message)) return true;
  return false;
}

/** True when the issue itself records repository code, PR, deploy or head-approval evidence. */
export function hasCodeEvidence(detail: IssueDetail | null): boolean {
  if (!detail) return false;
  const refs = detail.refs ?? [];
  if (prRef(refs) !== null || deployRefs(refs).length > 0) return true;
  if (refs.some((r) => r.kind === "commit")) return true;
  if ((detail.commits?.length ?? 0) > 0) return true;
  if ((detail.approvals?.heads?.length ?? 0) > 0) return true;
  if ((detail.reports ?? []).some((r) => Boolean(r.pr || r.sha))) return true;
  return false;
}

/**
 * CAD-2253: whether a work item shows software-repository delivery chrome
 * (Pull request / Code tab, Merge & Deployment rows).
 * - True whenever `detail` carries code/PR/commit/deploy/approval-head evidence.
 * - Epics without code evidence stay planning records (`false`).
 * - When `projectRepos` is known (`Array.isArray(projectRepos)`), follows `projectRepos.length > 0`
 *   so non-dev projects (`repos: []`) stay domain-neutral until code evidence is linked.
 * - When `projectRepos` is omitted (`undefined`), falls back to `detail.work?.type !== undefined`.
 */
export function hasCodeDelivery(
  detail: IssueDetail | null,
  projectRepos?: readonly unknown[] | null,
  hosted?: boolean,
): boolean {
  if (!detail) return false;
  if (hasCodeEvidence(detail)) return true;
  if (detail.work?.type === "epic") return false;
  if (Array.isArray(projectRepos)) return projectRepos.length > 0;
  if (hosted) return false;
  return detail.work?.type !== undefined;
}

/**
 * Newest recorded hosted assignment row (`agenticos-v2` returns `assignments`
 * ordered `updated_at DESC, id DESC`, so `rows[0]` wins on equal/missing timestamps).
 */
export function latestHostedAssignment(detail: IssueDetail | null): IssueAssignmentRow | null {
  const rows = detail?.local_assignment?.available ? detail.local_assignment.assignments : [];
  if (rows.length === 0) return null;
  return rows.reduce((best, cur) =>
    timeKey(cur.updated_at ?? null) > timeKey(best.updated_at ?? null) ? cur : best,
  );
}

/** Human-readable summary of a hosted work item's recorded assignment/owner state. */
export function hostedAssignmentText(
  detail: IssueDetail,
  t: (s: string) => string,
): string {
  const latest = latestHostedAssignment(detail);
  if (latest) {
    const actor = latest.target ?? detail.owner ?? t("Assigned");
    return `${actor} · ${t(latest.state)}`;
  }
  const runActor = detail.agent_run?.agent_name || detail.agent_run?.agent;
  if (runActor) {
    return detail.agent_run?.state
      ? `${runActor} · ${t(detail.agent_run.state)}`
      : runActor;
  }
  if (detail.owner) return detail.owner;
  if (
    detail.local_assignment &&
    !detail.local_assignment.available &&
    detail.local_assignment.reason !== "not_supported"
  ) {
    return t("Assignment state unavailable");
  }
  return t("Unassigned");
}

/**
 * Staged/decided assistant actions (`/api/assist/actions`) that explicitly
 * target or reference `issueId`. Bounded token matching prevents `CAD-22`
 * from matching `CAD-2253`.
 */
export function matchingStagedActions(
  issueId: string,
  rows: readonly StagedWrite[] | undefined,
): StagedWrite[] {
  if (!issueId || !rows || rows.length === 0) return [];
  const escaped = issueId.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const tokenRe = new RegExp(`(?:^|[^A-Za-z0-9_-])${escaped}(?:$|[^A-Za-z0-9_-])`);
  const hasToken = (text: string | null | undefined) => Boolean(text && tokenRe.test(text));
  return rows.filter(
    (row) =>
      row.result?.ticket === issueId ||
      row.target?.id === issueId ||
      hasToken(row.recordLink) ||
      hasToken(row.title) ||
      hasToken(row.reason) ||
      hasToken(row.raw),
  );
}

export function laneState(agents: CardAgent[]): string {
  if (agents.length === 0) return "none";
  const hot = agents.find((a) => a.state === "fenced" || a.state === "attention")?.state;
  if (hot) return hot;
  return agents[0].state || "idle";
}

export interface KickoffChoice {
  id: string;
  label: string;
  effort: string;
  models: { id: string; cost: string }[];
}

/** Local catalog used until `GET /api/issues/<id>/kickoff` answers. */
export const KICKOFF_CHOICES: KickoffChoice[] = [
  { id: "cursor", label: "Cursor", effort: "high", models: [{ id: "grok-4.7-high", cost: "Cursor plan" }] },
  {
    id: "devin",
    label: "Devin",
    effort: "max",
    models: [
      { id: "swe-2-medium", cost: "Free (quota)" },
      { id: "swe-2-high", cost: "Free (quota)" },
      { id: "swe-2-max", cost: "Free (quota)" },
    ],
  },
  {
    id: "openrouter",
    label: "OpenRouter",
    effort: "medium",
    models: [{ id: "openrouter/example-flash", cost: "Paid" }],
  },
];

export const EFFORTS = ["low", "medium", "high", "xhigh", "max"];
