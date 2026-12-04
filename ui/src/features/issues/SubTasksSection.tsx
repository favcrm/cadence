import { useId, useState } from "react";
import type { api } from "../../lib/api";
import { useLocale } from "../../lib/locale";
import type { IssueDetail, TicketSubTask } from "../../lib/types";
import Select from "../../ui/Select";
import { formatProfileName, type ProfileLookup } from "./ownerFormat";

const SUB_TASK_STATUSES: readonly TicketSubTask["status"][] = [
  "todo",
  "doing",
  "done",
  "blocked",
];

const SUB_TASK_CHIP: Record<TicketSubTask["status"], string> = {
  todo: "bg-ink-800 text-ink-300",
  doing: "bg-info/10 status-chip-doing",
  done: "bg-ok/10 status-chip-done",
  blocked: "bg-warn/10 text-warn",
};

function isSubTaskStatus(value: string): value is TicketSubTask["status"] {
  return (SUB_TASK_STATUSES as readonly string[]).includes(value);
}

/** Embedded sub-tasks card for multi-specialist execution within one deliverable ticket. */
export function SubTasksSection({
  detail,
  profiles,
  readOnly,
  onPatch,
}: {
  detail: IssueDetail;
  profiles?: readonly ProfileLookup[] | null;
  readOnly: boolean;
  onPatch: (body: Parameters<typeof api.patch>[1], verb: string) => Promise<void> | void;
}) {
  const { t, formatNumber } = useLocale();
  const headingId = useId();
  const [savingId, setSavingId] = useState<string | null>(null);
  const subTasks = detail.sub_tasks ?? [];

  if (subTasks.length === 0) return null;

  const doneCount = subTasks.filter((item) => item.status === "done").length;

  const updateStatus = (item: TicketSubTask, nextStatus: TicketSubTask["status"]) => {
    if (readOnly || item.status === nextStatus) return;
    const nextSubTasks = subTasks.map((entry) =>
      entry.id === item.id ? { ...entry, status: nextStatus } : entry,
    );
    setSavingId(item.id);
    void Promise.resolve(
      onPatch({ sub_tasks: nextSubTasks }, `${detail.id} sub-task ${item.id}`),
    ).finally(() => {
      setSavingId((current) => (current === item.id ? null : current));
    });
  };

  return (
    <section
      className="card grid grid-cols-[minmax(0,1fr)] gap-3"
      aria-labelledby={headingId}
      data-testid="sub-tasks-section"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h2 id={headingId} className="text-cardtitle font-semibold text-ink-100 m-0">
            {t("Sub-tasks")}
          </h2>
          <span className="num text-label text-ink-400" data-testid="sub-tasks-count">
            ({formatNumber(doneCount)}/{formatNumber(subTasks.length)})
          </span>
        </div>
        {savingId && (
          <span className="text-micro text-ink-400" role="status">
            {t("Saving…")}
          </span>
        )}
      </div>
      <ul className="m-0 p-0 list-none grid gap-2">
        {subTasks.map((item) => {
          const assignee = formatProfileName(item.profile_id, profiles);
          const deps = (item.depends_on ?? []).map((d) => d.trim()).filter((d) => d.length > 0);
          const outputRef = item.output_ref?.trim() || null;
          return (
            <li
              key={item.id}
              data-subtask-id={item.id}
              className="rounded-lg bg-ink-900/60 px-3 py-2.5 grid gap-1.5"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="min-w-0 flex flex-wrap items-center gap-2">
                  <span
                    className={`chip shrink-0 ${SUB_TASK_CHIP[item.status] ?? "bg-ink-800 text-ink-300"}`}
                    data-subtask-status={item.status}
                  >
                    {t(item.status)}
                  </span>
                  <span className="num text-micro text-ink-400 shrink-0">{item.id}</span>
                  <span className="text-secondary font-medium text-ink-100 min-w-0">
                    {item.title}
                  </span>
                </div>
                {!readOnly && (
                  <div className="shrink-0 w-28">
                    <Select
                      full
                      size="sm"
                      value={item.status}
                      disabled={savingId === item.id}
                      aria-label={`${t("Sub-task status")}: ${item.title}`}
                      options={SUB_TASK_STATUSES.map((status) => ({
                        value: status,
                        label: t(status),
                      }))}
                      onChange={(next) => {
                        if (isSubTaskStatus(next)) {
                          updateStatus(item, next);
                        }
                      }}
                    />
                  </div>
                )}
              </div>
              {(assignee || deps.length > 0 || outputRef) && (
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-micro text-ink-400">
                  {assignee && (
                    <span className="text-ink-300" data-subtask-profile={item.profile_id ?? undefined}>
                      {assignee}
                    </span>
                  )}
                  {deps.length > 0 && (
                    <span className="num" data-subtask-deps={deps.join(",")}>
                      {t("Depends on")}: {deps.join(", ")}
                    </span>
                  )}
                  {outputRef && (
                    <span className="num text-ink-300 break-all" data-subtask-output={outputRef}>
                      {t("Output")}: {outputRef}
                    </span>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
