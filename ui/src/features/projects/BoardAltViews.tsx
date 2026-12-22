import { useLocale } from "../../lib/locale";
import type { IssueCard } from "../../lib/types";
import { STATUS_CHIP } from "../issues/chips";

export function BoardScheduleView({ visible, onOpen }: { visible: IssueCard[]; onOpen: (id: string) => void }) {
  const { t } = useLocale();
  return (
    <section className="card p-4 space-y-3" aria-label={t("Schedule view")}>
      {visible.filter((i) => i.due_date || i.start_date).length === 0 ? (
        <p className="text-label text-ink-500">{t("No dated tasks yet. Add a start or due date on any task to see it on the schedule.")}</p>
      ) : (
        visible
          .filter((i) => i.due_date || i.start_date)
          .slice()
          .sort((a, b) => (a.due_date ?? a.start_date ?? "").localeCompare(b.due_date ?? b.start_date ?? ""))
          .map((item) => (
            <div key={item.id} className="flex flex-wrap items-center justify-between gap-2 border-b border-edge/60 pb-2 text-label">
              <div className="flex items-center gap-2 min-w-0">
                <span className="num text-micro text-ink-400">{item.start_date ? `${item.start_date} → ` : ""}{item.due_date ?? "—"}</span>
                <button type="button" className="lnk font-medium text-ink-100 truncate" onClick={() => onOpen(item.id)}>
                  {item.id} · {item.title}
                </button>
              </div>
              <span className={`chip ${STATUS_CHIP[item.status] ?? "bg-ink-800 text-ink-400"}`}>{t(item.status)}</span>
            </div>
          ))
      )}
    </section>
  );
}

export function BoardGalleryView({ visible, onOpen }: { visible: IssueCard[]; onOpen: (id: string) => void }) {
  const { t } = useLocale();
  return (
    <section className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3" aria-label={t("Deliverables gallery")}>
      {visible.filter((i) => i.deliverable).length === 0 ? (
        <p className="card p-4 text-label text-ink-500 sm:col-span-2 lg:col-span-3">
          {t("No deliverables submitted yet. Submitted agent and team deliverables appear here for visual review.")}
        </p>
      ) : (
        visible
          .filter((i) => i.deliverable)
          .map((item) => (
            <article key={item.id} className="card p-4 space-y-2 cursor-pointer hover:border-accent/40" onClick={() => onOpen(item.id)}>
              <div className="flex items-center justify-between gap-2 text-micro">
                <span className="num text-ink-400">{item.id} · v{item.deliverable!.version}</span>
                <span className={`pill ${item.deliverable!.status === "approved" ? "text-ok" : "text-accent"}`}>
                  {item.deliverable!.status.replace("_", " ")}
                </span>
              </div>
              <h3 className="text-cardtitle font-medium text-ink-100">{item.title}</h3>
              <p className="text-label text-ink-400 line-clamp-3">{item.deliverable!.summary}</p>
              {item.deliverable!.artifact && (
                <div className="text-micro num text-ink-500">{item.deliverable!.artifact}</div>
              )}
            </article>
          ))
      )}
    </section>
  );
}
