import { useState } from "react";
import type { AgentProfile } from "../../lib/generated/board-api";
import { useLocale } from "../../lib/locale";
import { prefetchIssue } from "../../lib/resources";
import type { IssueCard } from "../../lib/types";
import Link from "../../ui/Link";
import { STATUS_CHIP } from "../issues/chips";
import { issuePath } from "../issues/model";
import { formatTicketOwner } from "../issues/ownerFormat";
import { needsApproval } from "./work";

// The list's default order is attention-first — work in flight, then what
// could start, then the pile — rather than the kanban's column order.
const LIST_ORDER = new Map(
  ["doing", "review", "ready", "backlog", "done", "dropped"].map(
    (key, index) => [key, index],
  ),
);

export const byPriority = (a: IssueCard, b: IssueCard) =>
  a.priority.localeCompare(b.priority) ||
  a.id.localeCompare(b.id, undefined, { numeric: true });

export function IssueList({ issues, project, onOpen, sourceEmpty, profiles }: { issues: IssueCard[]; project: string; onOpen: (id: string) => void; sourceEmpty: boolean; profiles?: readonly AgentProfile[] | null }) {
  const { t, formatNumber } = useLocale();
  const [sort, setSort] = useState<{ key: "id" | "title" | "status" | "priority" | "owner"; direction: "asc" | "desc" }>({ key: "status", direction: "asc" });
  const sortRows = (key: typeof sort.key) => setSort((current) => ({
    key,
    direction: current.key === key && current.direction === "asc" ? "desc" : "asc",
  }));
  const rows = issues.slice().sort((a, b) => {
    const av =
      sort.key === "status"
        ? LIST_ORDER.get(a.status) ?? 99
        : sort.key === "priority"
          ? a.priority
          : sort.key === "owner"
            ? formatTicketOwner(a.owner, profiles) ?? ""
            : (a[sort.key] ?? "");
    const bv =
      sort.key === "status"
        ? LIST_ORDER.get(b.status) ?? 99
        : sort.key === "priority"
          ? b.priority
          : sort.key === "owner"
            ? formatTicketOwner(b.owner, profiles) ?? ""
            : (b[sort.key] ?? "");
    const result = typeof av === "number" && typeof bv === "number" ? av - bv : String(av).localeCompare(String(bv), undefined, { numeric: true });
    return (sort.direction === "asc" ? result : -result) || byPriority(a, b);
  });
  const header = (key: typeof sort.key, label: string) => (
    <button className="inline-flex items-center gap-1 hover:text-ink-200" onClick={() => sortRows(key)}>
      {label}<span className="text-ink-600">{sort.key === key ? (sort.direction === "asc" ? "↑" : "↓") : "↕"}</span>
    </button>
  );
  return (
    <section className="card board-list-card overflow-hidden reveal" aria-label={t("Project issue list")}>
      <div className="sm:hidden divide-y divide-ink-700/70">
        {rows.map((issue) => (
          <div key={issue.id} className="w-full text-left px-3.5 py-3.5 hover:bg-ink-850">
            <div className="flex items-center gap-2">
              <span className="num text-label text-ink-400">{issue.id}</span>
              <span className={`chip ${STATUS_CHIP[issue.status] ?? "bg-ink-800 text-ink-400"}`}>{t(issue.status)}</span>
              {needsApproval(issue) && (
                <span
                  className="badge-approval"
                  title={issue.pending_approval?.summary ?? issue.deliverable?.summary ?? t("Needs approval")}
                >
                  {t("Needs approval")}
                </span>
              )}
              <span className="num text-micro text-ink-500 ml-auto">{t(issue.priority)}</span>
            </div>
            <Link
              href={issuePath(issue.project, issue.id)}
              className="board-issue-title block text-left text-ink-100 mt-1.5 leading-[1.4] font-medium hover:text-accent"
              onMouseEnter={() => prefetchIssue(issue.id)}
              onFocus={() => prefetchIssue(issue.id)}
            >
              {issue.title}
            </Link>
            <div className="flex flex-wrap gap-x-3 gap-y-1 mt-2 text-micro text-ink-500">
              <span>{formatTicketOwner(issue.owner, profiles) ?? t("unassigned")}</span>
              <span>{issue.component ?? t("no component")}</span>
              <span>{formatNumber(issue.checks.done)}/{formatNumber(issue.checks.total)} {t("checks")}</span>
              {project === "all" && <span>{issue.project}</span>}
              <button type="button" className="board-preview-link ml-auto" aria-label={`${t("Preview")} ${issue.id}`} onClick={() => onOpen(issue.id)}>{t("Preview")}</button>
            </div>
          </div>
        ))}
        {rows.length === 0 && !sourceEmpty && <div className="px-4 py-10 text-center text-ink-500">{t("No issues match this view.")}</div>}
      </div>
      <div className="hidden sm:block overflow-x-auto">
        <table className="w-full min-w-[46rem] text-label">
          <thead>
            <tr className="border-b border-ink-700 text-left">
              <th className="slabel font-normal px-4 py-2.5">{header("id", t("issue"))}</th>
              {project === "all" && <th className="slabel font-normal px-3 py-2.5">{t("project")}</th>}
              <th className="slabel font-normal px-3 py-2.5">{header("status", t("status"))}</th>
              <th className="slabel font-normal px-3 py-2.5">{header("priority", t("priority"))}</th>
              <th className="slabel font-normal px-3 py-2.5">{header("owner", t("owner"))}</th>
              <th className="slabel font-normal px-3 py-2.5">{t("component / tags")}</th>
              <th className="slabel font-normal px-3 py-2.5 text-right">{t("checks")}</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-ink-700/70">
            {rows.map((issue) => (
              <tr key={issue.id} className="hover:bg-ink-850 transition-colors">
                <td className="px-4 py-3 min-w-0 max-w-[28rem]">
                  <div className="min-w-0">
                    <span className="num text-ink-500">{issue.id}</span>
                    <Link
                      href={issuePath(issue.project, issue.id)}
                      className="block text-left text-ink-200 hover:text-accent truncate mt-0.5 max-w-full"
                      title={issue.title}
                      onMouseEnter={() => prefetchIssue(issue.id)}
                      onFocus={() => prefetchIssue(issue.id)}
                    >
                      {issue.title}
                    </Link>
                    <button type="button" className="board-preview-link mt-1" aria-label={`${t("Preview")} ${issue.id}`} onClick={() => onOpen(issue.id)}>{t("Preview")}</button>
                  </div>
                </td>
                {project === "all" && <td className="px-3 py-3 align-top num text-ink-400">{issue.project}</td>}
                <td className="px-3 py-3 align-top">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className={`chip ${STATUS_CHIP[issue.status] ?? "bg-ink-800 text-ink-400"}`}>{t(issue.status)}</span>
                    {needsApproval(issue) && (
                      <span
                        className="badge-approval"
                        title={issue.pending_approval?.summary ?? issue.deliverable?.summary ?? t("Needs approval")}
                      >
                        {t("Needs approval")}
                      </span>
                    )}
                  </div>
                </td>
                <td className="px-3 py-3 align-top num text-ink-300">{t(issue.priority)}</td>
                <td
                  className="px-3 py-3 align-top num text-ink-400"
                  title={(() => {
                    const label = formatTicketOwner(issue.owner, profiles);
                    return label && issue.owner && label !== issue.owner ? issue.owner : undefined;
                  })()}
                >
                  {formatTicketOwner(issue.owner, profiles) ?? t("unassigned")}
                </td>
                <td className="px-3 py-3 align-top min-w-[11rem]">
                  <span className="text-ink-400">{issue.component ?? "—"}</span>
                  {(issue.tags ?? []).length > 0 && (
                    <div className="flex flex-wrap gap-1 mt-1">
                      {issue.tags!.map((tag) => <span key={tag} className="chip bg-ink-800 text-ink-500">#{tag}</span>)}
                    </div>
                  )}
                </td>
                <td className="px-3 py-3 align-top text-right num text-ink-400">
                  {formatNumber(issue.checks.done)}/{formatNumber(issue.checks.total)}
                  {issue.blocked && <span className="block text-fail text-micro">{t("blocked")}</span>}
                </td>
              </tr>
            ))}
            {rows.length === 0 && !sourceEmpty && <tr><td colSpan={project === "all" ? 7 : 6} className="px-4 py-10 text-center text-ink-500">{t("No issues match this view.")}</td></tr>}
          </tbody>
        </table>
      </div>
    </section>
  );
}
