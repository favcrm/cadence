import SafeLink from "../../ui/SafeLink";
import { useState, type FormEvent } from "react";
import { api } from "../../lib/api";
import type { ResourceState } from "../../lib/cache";
import { useTranslate } from "../../lib/locale";
import type { IssueCard, MilestoneRow } from "../../lib/types";
import Button from "../../ui/Button";
import { ResourceGate, StaleChip } from "../../ui/ResourceStatus";
import { HealthBadge, HealthReasons, ProgressBar } from "./HealthBadge";
import { checkpointDate, checkpointLabel, checkpointWork, scheduleLabel } from "./roadmap";
import { useMilestones } from "./useMilestones";
import { healthView, progressView } from "./work";

export default function Milestones({ project, issues, onOpenIssue, embedded = false }: {
  project: string; issues: ResourceState<IssueCard[]>; onOpenIssue: (id: string) => void; embedded?: boolean;
}) {
  const t = useTranslate();
  const { state, retry } = useMilestones(project, issues.asOf);
  const [showClosed, setShowClosed] = useState(false);
  const [adding, setAdding] = useState(false);
  const [mId, setMId] = useState("");
  const [mTitle, setMTitle] = useState("");
  const [mDate, setMDate] = useState("");
  const [mExit, setMExit] = useState("");
  const [saving, setSaving] = useState(false);
  const [saveErr, setSaveErr] = useState<string | null>(null);
  const rows = state.data ?? [];
  const closed = rows.filter((m) => m.status === "achieved" || m.status === "cancelled");
  const visible = rows.filter((m) => showClosed || !closed.includes(m));
  const undefinedCount = rows.filter((m) => !m.configured).length;
  const errors = [...new Set(rows.map((m) => m.config_error).filter(Boolean))];
  const Wrap = embedded ? "section" : "main";
  const createMilestone = (e: FormEvent) => {
    e.preventDefault();
    if (!mId.trim() || !mTitle.trim() || saving) return;
    setSaving(true);
    setSaveErr(null);
    api
      .upsertMilestone(project, {
        id: mId.trim(),
        title: mTitle.trim(),
        target_date: mDate || undefined,
        exit: mExit.trim() || undefined,
        status: "planned",
      })
      .then(() => {
        setAdding(false);
        setMId("");
        setMTitle("");
        setMDate("");
        setMExit("");
        retry();
      })
      .catch((err: unknown) => setSaveErr(err instanceof Error ? err.message : String(err)))
      .finally(() => setSaving(false));
  };
  return <Wrap className={embedded ? "mb-8 min-w-0" : "px-4 lg:px-8 pt-5 pb-9 min-w-0"} aria-label={t("milestones")}>
    <div className="flex flex-wrap items-center gap-3 mb-2">
      {embedded ? (
        <h2 className="text-section font-semibold text-ink-100 m-0">{t("Milestones")}</h2>
      ) : (
        <h1 className="text-section font-semibold text-ink-100">{t("Milestones")}</h1>
      )}
      <StaleChip state={state} />
      {project && project !== "all" && (
        <Button size="sm" variant="ghost" onClick={() => setAdding((v) => !v)}>
          {adding ? t("Cancel") : t("+ New milestone")}
        </Button>
      )}
      {closed.length > 0 && <button className="lnk text-label ml-auto" aria-pressed={showClosed} onClick={() => setShowClosed(!showClosed)}>{showClosed ? t("Hide achieved & cancelled") : t("Show achieved & cancelled")} ({closed.length})</button>}
    </div>
    {adding && (
      <form noValidate onSubmit={createMilestone} className="card p-4 mb-4 space-y-2">
        <div className="grid gap-2 sm:grid-cols-3">
          <input className="field" placeholder={t("ID (e.g. m2)")} value={mId} onChange={(e) => setMId(e.target.value)} required />
          <input className="field" placeholder={t("Milestone title")} value={mTitle} onChange={(e) => setMTitle(e.target.value)} required />
          <input className="field" type="date" value={mDate} onChange={(e) => setMDate(e.target.value)} />
        </div>
        <input className="field w-full" placeholder={t("Completion criteria (optional)")} value={mExit} onChange={(e) => setMExit(e.target.value)} />
        {saveErr && <p className="text-label text-fail" role="alert">{saveErr}</p>}
        <div className="flex justify-end">
          <Button type="submit" size="sm" variant="primary" loading={saving}>{t("Save milestone")}</Button>
        </div>
      </form>
    )}
    {!embedded && <p className="text-label text-ink-500 mb-5">{t("Delivery checkpoints: what needs to be true, who owns it, and when it’s due.")}</p>}
    <ResourceGate state={state} loading="Loading roadmap…" failed="Could not load milestones" onRetry={retry} />
    {errors.map((error) => <p key={error} className="project-summary-card p-3 mb-3 text-label text-warn" role="note">{error}</p>)}
    {undefinedCount > 0 && <p className="roadmap-notice" role="note">{undefinedCount} {undefinedCount === 1 ? t("checkpoint needs a definition") : t("checkpoints need definitions")}. {t("Tasks are linked, but the goal, owner, dates, and completion criteria haven’t been set.")}</p>}
    {state.data && visible.length === 0 && <p className="project-summary-card text-secondary text-ink-400">{rows.length ? t("No upcoming or active milestones.") : t("No delivery checkpoints yet.")}</p>}
    <ol className="milestone-roadmap" aria-label={t("Delivery roadmap")}>
      {visible.map((milestone) => <MilestoneCheckpoint key={milestone.id} milestone={milestone} rows={rows} onOpenIssue={onOpenIssue} />)}
    </ol>
  </Wrap>;
}

export function MilestoneCheckpoint({ milestone: m, rows, onOpenIssue }: {
  milestone: MilestoneRow; rows: MilestoneRow[]; onOpenIssue: (id: string) => void;
}) {
  const t = useTranslate();
  const health = healthView(m.health, undefined, t);
  const schedule = scheduleLabel(m, t);
  const tasks = m.tasks ?? m.issues;
  const pending = (m.depends_on ?? []).filter((id) => rows.find((row) => row.id === id)?.status !== "achieved");
  const finished = m.status === "achieved" || m.status === "cancelled";
  return <li className="milestone-checkpoint project-card-padding" data-milestone={m.id} data-checkpoint-status={m.status ?? "undefined"}>
    <div className="checkpoint-heading">
      <div className="min-w-0">
        <div className="flex flex-wrap items-center gap-2 mb-2"><span className="num text-micro text-ink-500">{m.id}</span><span className={`chip ${m.status === "active" ? "bg-accent/10 text-accent" : m.status === "achieved" ? "bg-ok/10 text-ok" : "bg-ink-800 text-ink-400"}`}>{checkpointLabel(m, t)}</span>{schedule && <span className="text-micro text-warn">{schedule}</span>}</div>
        <h2 className="text-cardtitle font-medium text-ink-100 break-words">{m.title ?? `Checkpoint ${m.id}`}</h2>
        {m.description && <p className="text-label text-ink-400 mt-1.5 max-w-[75ch] break-words">{m.description}</p>}
      </div>
      <dl className="checkpoint-metadata">
        <div><dt>{t("Owner")}</dt><dd>{m.owner ?? t("Unassigned")}</dd></div>
        {checkpointDate(m.start_date) && <div><dt>{t("Start")}</dt><dd><time dateTime={m.start_date!}>{checkpointDate(m.start_date)}</time></dd></div>}
        <div><dt>{t("Target")}</dt><dd>{checkpointDate(m.target_date) ? <time dateTime={m.target_date!}>{checkpointDate(m.target_date)}</time> : t("Not scheduled")}</dd></div>
        {checkpointDate(m.completed_date) && <div><dt>{t("Achieved")}</dt><dd><time dateTime={m.completed_date!}>{checkpointDate(m.completed_date)}</time></dd></div>}
      </dl>
    </div>
    {m.exit && <div className="checkpoint-criteria"><span className="slabel">{t("Completion criteria")}</span><p className="text-secondary text-ink-200 mt-1 break-words max-w-[85ch]">{m.exit}</p></div>}
    {pending.length > 0 && !finished && <p className="text-label text-warn mt-3">{t("Depends on")} {pending.join(", ")} · {pending.length === 1 ? t("checkpoint is") : t("checkpoints are")} {t("still open")}</p>}
    <div className="checkpoint-work"><span className="text-label text-ink-400">{checkpointWork(m, t)}</span>{!finished && health.state !== "on_track" && <HealthBadge view={health} />}{m.epics.length > 0 && <span className="text-micro text-ink-500">{m.epics.length} {m.epics.length === 1 ? t("contributing epic") : t("contributing epics")}</span>}</div>
    <details className="checkpoint-details">
      <summary>{t("Work & evidence")}</summary>
      <div className="checkpoint-detail-grid">
        <section className="min-w-0"><h3 className="slabel mb-3">{t("Work progress · weighted by task size")}</h3><ProgressBar view={progressView(m.progress, t)} tone={health.tone} t={t} /><p className="text-micro text-ink-500 mt-2 mb-3">{t("Task completion supports the checkpoint. Achievement is recorded separately.")}</p><HealthReasons view={health} t={t} />
          {m.epics.length > 0 && <div className="mt-4"><h3 className="slabel mb-2">{t("Contributing epics")}</h3><ul className="checkpoint-links">{m.epics.map((e) => <li key={e.id}><button onClick={() => onOpenIssue(e.id)}><span className="num text-micro text-accent">{e.id}</span><span>{e.title}</span>{e.task_count !== undefined && <small>{e.task_count} tasks</small>}</button></li>)}</ul></div>}
          {tasks.length > 0 && <div className="mt-4"><h3 className="slabel mb-2">{m.tasks ? t("Scoped tasks") : t("Issues outside epics")}</h3><ul className="checkpoint-links">{tasks.map((task) => <li key={task.id}><button onClick={() => onOpenIssue(task.id)}><span className="num text-micro text-accent">{task.id}</span><span>{task.title}</span><small className={task.blocked ? "text-warn" : ""}>{task.blocked ? t("Blocked") : task.status}</small></button></li>)}</ul></div>}
        </section>
        <section className="min-w-0"><h3 className="slabel mb-2">{t("Completion evidence")}</h3>{m.evidence?.length ? <ul className="space-y-2 text-label text-ink-300 break-words">{m.evidence.map((entry, i) => <li key={i}>{/^https?:\/\//i.test(entry) ? <SafeLink className="lnk break-all" href={entry}>{entry} ↗</SafeLink> : entry}</li>)}</ul> : <p className="text-label text-ink-500">{t("No evidence recorded.")}</p>}
          {!!m.depends_on?.length && <div className="mt-5"><h3 className="slabel mb-2">{t("Dependencies")}</h3><ul className="space-y-2 text-label text-ink-400">{m.depends_on.map((id) => { const row = rows.find((r) => r.id === id); return <li key={id}><span className="num">{id}</span>{row?.title ? ` · ${row.title}` : ""} · {row ? checkpointLabel(row, t) : t("Unknown checkpoint")}</li>; })}</ul></div>}
        </section>
      </div>
    </details>
  </li>;
}
