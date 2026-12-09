import { useWriteBlock } from "../auth/WriteGate";
import { issuePath } from "../issues/model";
import { formatTicketOwner } from "../issues/ownerFormat";
import { PRIORITY_CHIP } from "../issues/chips";
import type { AgentProfile } from "../../lib/generated/board-api";
import { prefetchIssue } from "../../lib/resources";
import { navigate } from "../../lib/useLocation";
import { useNavigation } from "../../../screen-ui/src/navigation";
import type { IssueCard } from "../../lib/types";
import { needsApproval } from "./work";
import Link from "../../ui/Link";
import { useLocale } from "../../lib/locale";


function prLabel(issue: IssueCard): string | null {
  const ref = issue.refs.find((r) => r.kind === "pr");
  if (!ref) return null;
  if (ref.label) return ref.label;
  const m = ref.url?.match(/\/pull\/(\d+)/) ?? ref.url?.match(/#(\d+)/);
  return m ? `PR #${m[1]}` : "PR";
}

interface Props {
  issue: IssueCard;
  parentTitle?: string;
  busyBy: string[];
  /** False on a read-only board — cards never start a drag. */
  canDrag?: boolean;
  profiles?: readonly AgentProfile[] | null;
  onOpen: (id: string) => void;
}

/** Why a card is not draggable — surfaced on hover. */
export function noDragReason(t: Pick<IssueCard, "container" | "status_source">): string | null {
  if (t.container) return "container — status rolls up from its children";
  if (t.status_source !== "file")
    return `status is derived from ${t.status_source} — set it there`;
  return null;
}

export default function Card({
  issue,
  parentTitle,
  busyBy,
  canDrag = true,
  profiles,
  onOpen,
}: Props) {
  const { t: tr, formatNumber } = useLocale();
  const navigation = useNavigation();
  const t = issue;
  const openIssuePage = () => {
    const dest = issuePath(t.project, t.id);
    if (navigation) navigation.navigate(dest);
    else navigate(dest);
  };
  const derived = t.status_source !== "file";
  const block = useWriteBlock(!canDrag);
  const noDrag = noDragReason(t) ?? block;
  const pr = prLabel(t);
  const meta: React.ReactNode[] = [];
  const ownerLabel = formatTicketOwner(t.owner, profiles);
  if (ownerLabel) {
    meta.push(
      <span
        key="o"
        className="inline-flex items-center gap-1.5 text-ink-400"
        title={t.owner && ownerLabel !== t.owner ? t.owner : undefined}
      >
        {busyBy.length > 0 && <i className="w-1.5 h-1.5 rounded-full bg-info" />}
        {ownerLabel}
      </span>,
    );
  }
  if (pr) meta.push(<span key="pr">{pr}</span>);
  if (t.due_date) {
    const overdue = t.status !== "done" && t.status !== "dropped" && t.due_date < new Date().toISOString().slice(0, 10);
    meta.push(
      <span key="due" className={overdue ? "text-fail font-medium num" : "text-ink-400 num"} title={tr("Due date")}>
        {overdue ? `${tr("Overdue")} ${t.due_date}` : t.due_date}
      </span>,
    );
  }
  const approvalPending = needsApproval(t);
  if (approvalPending) {
    meta.push(
      <span
        key="needs-approval"
        className="badge-approval"
        title={t.pending_approval?.summary ?? t.deliverable?.summary ?? tr("Needs approval")}
      >
        {tr("Needs approval")}
      </span>,
    );
  }
  if (t.deliverable && !approvalPending) {
    meta.push(
      <span
        key="deliv"
        className={t.deliverable.status === "approved" ? "text-ok font-medium" : "text-accent font-medium"}
        title={t.deliverable.summary}
      >
        {t.deliverable.status === "approved"
          ? `${tr("Approved")} v${t.deliverable.version}`
          : `${tr("Review")} v${t.deliverable.version}`}
      </span>,
    );
  }
  if (t.checks.total > 0) {
    meta.push(
      <span key="ck" title={tr("checklist")}>
        {formatNumber(t.checks.done)}/{formatNumber(t.checks.total)} {tr("done")}
      </span>,
    );
  }

  return (
    <article
      aria-label={`${t.id} ${t.title}`}
      draggable={!noDrag}
      title={noDrag ?? undefined}
      onDragStart={(e) => {
        if (noDrag) return;
        e.dataTransfer.setData("text/plain", t.id);
        e.dataTransfer.effectAllowed = "move";
        e.currentTarget.classList.add("opacity-35");
      }}
      onDragEnd={(e) => e.currentTarget.classList.remove("opacity-35")}
      onMouseEnter={() => prefetchIssue(t.id)}
      onClick={(e) => {
        if ((e.target as Element | null)?.closest("a, button")) return;
        openIssuePage();
      }}
      className={`card board-issue-card ${t.status === "done" ? "opacity-70" : ""} ${
        noDrag ? "cursor-pointer" : "cursor-pointer active:cursor-grabbing"
      }`}
    >
      <div className="flex items-center gap-1.5 flex-wrap">
        <Link
          href={issuePath(t.project, t.id)}
          className="num text-label text-ink-100 font-medium"
          onMouseEnter={() => prefetchIssue(t.id)}
          onFocus={() => prefetchIssue(t.id)}
        >
          {t.id}
        </Link>
        <span className={`chip ${PRIORITY_CHIP[t.priority] ?? PRIORITY_CHIP.P2}`}>
          {t.priority}
        </span>
        {derived && (
          <span
            className="chip bg-info/10 text-info"
            title={`${tr("status derived from")} ${tr(t.status_source)} ${tr("not set by hand")}`}
          >
            {tr(t.status_source === "job" ? "job" : "derived")}
          </span>
        )}
        {t.component && (
          <span className="chip bg-ink-800 text-ink-500">{t.component}</span>
        )}
        {t.blocked && (
          <span
            className="chip bg-warn/10 text-warn ml-auto"
            title={t.blocked_reason ?? undefined}
          >
            {t.blocked_reason ?? tr("blocked")}
          </span>
        )}
      </div>
      <h3 className="mt-2 text-secondary leading-[1.45]">
        <Link
          href={issuePath(t.project, t.id)}
          className="board-issue-title text-ink-200 hover:text-accent"
          onMouseEnter={() => prefetchIssue(t.id)}
          onFocus={() => prefetchIssue(t.id)}
        >
          {t.title}
        </Link>
      </h3>
      {(t.agents?.length ?? 0) > 0 && (
        <div className="mt-1.5 flex flex-wrap gap-1.5">
          {t.agents!.map((a) => (
            <span
              key={`${a.alias}:${a.task}`}
              className="chip bg-ink-800 !py-[.1rem] text-ink-400"
              title={`${a.alias} · ${tr("task")} ${a.task} (${a.task_state})${
                a.message ? ` · ${a.message}` : ""
              }`}
            >
              <i
                className={`w-1.5 h-1.5 rounded-full ${
                  a.state === "attention"
                    ? "bg-fail"
                    : a.message
                      ? "bg-info"
                      : "bg-ink-600"
                }`}
              />
              {a.alias}
              <span className="text-ink-600">{a.task_state}</span>
            </span>
          ))}
        </div>
      )}
      {(t.tags?.length ?? 0) > 0 && (
        <div className="mt-1.5 flex flex-wrap gap-1">
          {t.tags!.map((tag) => (
            <span
              key={tag}
              className="chip bg-ink-800 !py-[.1rem] text-ink-400"
            >
              #{tag}
            </span>
          ))}
        </div>
      )}
      {t.parent && (
        <div className="mt-1.5 num text-micro text-ink-500" title={parentTitle}>
          {tr("in")} {t.parent}
        </div>
      )}
      {meta.length > 0 && (
        <div className="mt-2.5 flex flex-wrap items-center gap-x-2.5 gap-y-1 num text-micro text-ink-500">
          {meta}
        </div>
      )}
      {t.blocked_by.length > 0 && (
        <div
          className={`mt-1.5 num text-micro ${
            t.blocked ? "text-warn/80" : "text-ink-500"
          }`}
        >
          {tr(t.blocked ? "waits on" : "after")} {t.blocked_by.join(" · ")}
        </div>
      )}
      <button type="button" className="board-preview-link mt-3" aria-label={`${tr("Preview")} ${t.id}`} onClick={(e) => { e.stopPropagation(); onOpen(t.id); }}>{tr("Preview")}</button>
    </article>
  );
}
