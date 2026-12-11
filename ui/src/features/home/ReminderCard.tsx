import { createContext, useEffect, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { clockInZone, fmtInZone } from "../../lib/timeZone";
import type { ReminderSchedule, Routine } from "../../lib/types";
import { TurnCard, type CardDensity } from "../../ui/TurnCard";
import { routinesApi } from "../agents/routinesApi";
import { ticketReminderCondition } from "../decisions/reminderPreview";
import { parseToolCall } from "./turnCards";
import { toolSteps, type ThreadEntry } from "./thread";

type Receipt = { id: string; text: string; next_due_at: number | null; timezone: string | null; when?: { kind: "ticket_status"; issueId: string; toStatus: string }; already_at_target?: boolean };

export const PrivateRemindersContext = createContext(false);

const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

export function reminderStatus(state: NonNullable<Routine["reminder_state"]>): {
  label: string;
  tone: "ok" | "warn" | "ink";
} {
  const labels = {
    scheduled: "Scheduled", waiting: "Waiting for event", posting: "Posting",
    posted: "Posted in Home", posted_late: "Posted late in Home", missed: "Missed",
    failed: "Failed", cancelled: "Cancelled", paused: "Paused",
  };
  return {
    label: labels[state],
    tone: state === "scheduled" || state === "waiting" ? "ok"
      : state === "posting" || state === "failed" || state === "missed" ? "warn" : "ink",
  };
}

// Resolve the requested wall clock against both sides of a possible DST change.
// Refuse gaps and folds rather than silently choosing an instant.
function zonedDateTime(wall: string, zone: string): string | null {
  if (!/^\d{4}-\d\d-\d\dT\d\d:\d\d$/.test(wall)) return null;
  const value = Date.parse(`${wall}Z`);
  if (!Number.isFinite(value)) return null;
  const matches = new Set<number>();
  for (const sample of [value - 86400000, value + 86400000]) {
    const clock = clockInZone(sample / 1000, zone);
    if (!clock) return null;
    const offset = Date.parse(`${clock.day}T${clock.time}Z`) - sample;
    const candidate = value - offset;
    const actual = clockInZone(candidate / 1000, zone);
    if (actual && `${actual.day}T${actual.time}` === wall) matches.add(candidate);
  }
  if (matches.size !== 1) return null;
  const offsetMinutes = (value - [...matches][0]!) / 60000;
  const sign = offsetMinutes < 0 ? "-" : "+";
  const offset = Math.abs(offsetMinutes);
  return `${wall}${sign}${String(Math.floor(offset / 60)).padStart(2, "0")}:${String(offset % 60).padStart(2, "0")}`;
}

function receipts(entries: readonly ThreadEntry[]): Receipt[] {
  const found = new Map<string, Receipt>();
  for (const step of toolSteps(entries)) {
    if (!step.id || step.result?.payload?.tool_use_id !== step.id || step.error || step.refused) continue;
    const call = parseToolCall(step.call.text);
    if (call?.name !== "use_tool" || call.args.id !== "cadence:reminder_propose") continue;
    let value: unknown = step.result.payload;
    try { value = JSON.parse(step.result.text); } catch { /* payload may carry the result */ }
    if (!value || typeof value !== "object") continue;
    const result = value as Record<string, unknown>;
    if (result.status !== "scheduled" || !result.reminder || typeof result.reminder !== "object") continue;
    const r = result.reminder as Record<string, unknown>;
    if (typeof r.id !== "string" || !/^rtn_[a-f0-9]{32}$/.test(r.id) || typeof r.text !== "string"
      || !(r.next_due_at === null || (typeof r.next_due_at === "number" && Number.isFinite(r.next_due_at)))
      || !(r.timezone === null || typeof r.timezone === "string")) continue;
    const whenValue = r.when;
    let when: Receipt["when"];
    if (whenValue !== undefined) {
      if (!whenValue || typeof whenValue !== "object" || !("kind" in whenValue) || whenValue.kind !== "ticket_status"
        || !("issueId" in whenValue) || typeof whenValue.issueId !== "string"
        || !("toStatus" in whenValue) || typeof whenValue.toStatus !== "string") continue;
      when = { kind: "ticket_status", issueId: whenValue.issueId, toStatus: whenValue.toStatus };
    }
    found.set(r.id, { id: r.id, text: r.text, next_due_at: r.next_due_at, timezone: r.timezone, when, already_at_target: r.already_at_target === true });
  }
  return [...found.values()];
}

function Text({ text }: { text: string }) {
  const t = useTranslate();
  return text.length > 400 || text.split("\n").length > 6
    ? <details><summary>{t("Show full message")}</summary><p className="whitespace-pre-wrap break-words">{text}</p></details>
    : <p className="whitespace-pre-wrap break-words">{text}</p>;
}

export function ReminderControls({ routine, onChange }: { routine: Routine; onChange: (routine: Routine, action: "edit" | "cancel" | "restore" | "repeat") => void }) {
  const t = useTranslate();
  const [draft, setDraft] = useState<ReminderSchedule | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [repeatRequest, setRepeatRequest] = useState<{ id: string; schedule: string } | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  if (!routine.reminder_state || !routine.reminder_schedule) return null;
  const state = routine.reminder_state;
  const active = state === "scheduled" || state === "waiting" || state === "paused";
  const completed = state === "posted" || state === "posted_late" || state === "missed" || state === "failed";
  const openDraft = () => {
    const schedule = routine.reminder_schedule!;
    setDraft("at" in schedule ? { ...schedule, at: schedule.at.slice(0, 16) } : schedule);
    setError(null);
  };
  const act = async (action: "edit" | "cancel" | "restore" | "repeat", schedule?: ReminderSchedule) => {
    if (busy) return;
    setBusy(true); setError(null); setNotice(null);
    const scheduleKey = action === "repeat" ? JSON.stringify(schedule) : "";
    const requestId = action === "repeat" ? (repeatRequest?.schedule === scheduleKey ? repeatRequest.id : crypto.randomUUID().replace(/-/g, "")) : undefined;
    if (requestId) setRepeatRequest({ id: requestId, schedule: scheduleKey });
    try {
      const response = await routinesApi.update(routine.id, { reminder: { action, ...(schedule ? { schedule } : {}), ...(requestId ? { request_id: requestId } : {}) } });
      if (response.ok !== true || !response.routine) throw new Error(t("The result could not be confirmed. Check again before making another change."));
      onChange(response.routine, action); setDraft(null); setRepeatRequest(null);
      setNotice(t(action === "repeat" ? "A new reminder was scheduled." : action === "cancel" ? "Reminder cancelled." : action === "restore" ? "Reminder restored." : "Reminder updated."));
    } catch (e) { setError(e instanceof Error ? e.message : t("Could not update reminder.")); }
    finally { setBusy(false); }
  };
  return <div className="space-y-2" data-reminder-controls>
    <div className="flex flex-wrap gap-2">
      {active && <><button type="button" className="lnk" disabled={busy} onClick={openDraft}>{t("Edit")}</button><button type="button" className="lnk" disabled={busy} onClick={() => void act("cancel")}>{t("Cancel reminder")}</button></>}
      {state === "cancelled" && <button type="button" className="lnk" disabled={busy} onClick={() => void act("restore")}>{t("Undo cancellation")}</button>}
      {completed && <button type="button" className="lnk" disabled={busy} onClick={openDraft}>{t("Repeat reminder")}</button>}
    </div>
    {draft && <form className="rtn-drawer-form" onSubmit={(e) => {
      e.preventDefault();
      if ("at" in draft) {
        const original = routine.reminder_schedule;
        const at = !completed && original && "at" in original && original.timezone === draft.timezone && original.at.slice(0, 16) === draft.at
          ? original.at
          : zonedDateTime(draft.at, draft.timezone);
        if (!at) { setError(t("Choose a valid, unambiguous date and time in this time zone.")); return; }
        void act(completed ? "repeat" : "edit", { ...draft, at });
      } else void act(completed ? "repeat" : "edit", draft);
    }}>
      <label>{t("Reminder")}<textarea className="rtn-input" required value={draft.text} onChange={(e) => setDraft({ ...draft, text: e.target.value })} /></label>
      {"when" in draft ? <><label>{t("Ticket")}<input className="rtn-input" required value={draft.when.issueId} onChange={(e) => setDraft({ ...draft, when: { ...draft.when, issueId: e.target.value } })} /></label><label>{t("Status")}<input className="rtn-input" required value={draft.when.toStatus} onChange={(e) => setDraft({ ...draft, when: { ...draft.when, toStatus: e.target.value } })} /></label></> : <><label>{t("Time zone")}<input className="rtn-input" required value={draft.timezone} onChange={(e) => setDraft({ ...draft, timezone: e.target.value })} /></label>{"at" in draft ? <label>{t("Date and time")}<input className="rtn-input" type="datetime-local" required value={draft.at} onChange={(e) => setDraft({ ...draft, at: e.target.value })} /></label> : <><label>{t("Weekday")}<select className="rtn-input" value={draft.weekday} onChange={(e) => setDraft({ ...draft, weekday: Number(e.target.value) })}>{WEEKDAYS.map((day, index) => <option key={day} value={index}>{t(day)}</option>)}</select></label><label>{t("Time")}<input className="rtn-input" type="time" required value={`${String(draft.hour).padStart(2, "0")}:${String(draft.minute).padStart(2, "0")}`} onChange={(e) => { const [hour, minute] = e.target.value.split(":").map(Number); setDraft({ ...draft, hour: hour!, minute: minute! }); }} /></label></>}</>}
      <div className="flex gap-2"><button type="submit" className="lnk" disabled={busy}>{t(completed ? "Repeat reminder" : "Save")}</button><button type="button" className="lnk" onClick={() => setDraft(null)}>{t("Back")}</button></div>
    </form>}
    {error && <p role="alert" className="text-fail">{error}</p>}
    {notice && <p role="status">{notice}</p>}
  </div>;
}

function ReceiptCard({ receipt, density }: { receipt: Receipt; density: CardDensity }) {
  const t = useTranslate();
  const [routine, setRoutine] = useState<Routine | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const load = async () => { setLoading(true); setError(null); try { const res = await routinesApi.show(receipt.id); setRoutine(res.routine); } catch (e) { setError(e instanceof Error ? e.message : t("Could not load reminder.")); } finally { setLoading(false); } };
  useEffect(() => {
    let live = true;
    routinesApi.show(receipt.id).then((res) => { if (live) setRoutine(res.routine); }).catch(() => {});
    return () => { live = false; };
  }, [receipt.id]);
  const state = routine?.reminder_state ?? (receipt.when ? "waiting" : "scheduled");
  const { label, tone } = reminderStatus(state);
  const schedule = routine?.reminder_schedule;
  const when = schedule ? ("when" in schedule ? schedule.when : undefined) : receipt.when;
  const zone = schedule && "timezone" in schedule ? schedule.timezone : receipt.timezone;
  const due = schedule && "at" in schedule ? Date.parse(schedule.at) / 1000 : receipt.next_due_at;
  const trigger = when ? ticketReminderCondition(when, t)
    : schedule && "weekday" in schedule
      ? `${t("Weekly")} · ${t(WEEKDAYS[schedule.weekday] ?? "")} ${String(schedule.hour).padStart(2, "0")}:${String(schedule.minute).padStart(2, "0")} (${schedule.timezone})`
      : due !== null ? `${fmtInZone(due, zone) ?? ""} (${zone ?? "UTC"})` : t("No upcoming occurrence");
  return <TurnCard
    data-reminder-receipt kind="reminder" label={t("Reminder")} kindLabel={t("Reminder")}
    status={{ text: t(label), tone: tone === "ink" ? "muted" : tone }}
    density={density} className="card chatcard" bodyClassName="chatcard-body"
  >
    <Text text={schedule?.text ?? receipt.text} />
    <dl className="turncard-fields">
      <div className="turncard-field"><dt>{t("Trigger")}</dt><dd>{trigger}</dd></div>
      <div className="turncard-field"><dt>{t("Destination")}</dt><dd>{t("Private Home")}</dd></div>
    </dl>
    {state === "waiting" && receipt.already_at_target && when?.issueId === receipt.when?.issueId &&
      when?.toStatus === receipt.when?.toStatus && <p>{t("Already at this status. The reminder waits for the next change into it.")}</p>}
    {routine ? (routine.reminder_state && routine.reminder_schedule ? <ReminderControls routine={routine} onChange={(next, action) => { if (action !== "repeat") setRoutine(next); }} /> : <p>{t("Reminder management is unavailable.")}</p>) : <button type="button" className="lnk" disabled={loading} onClick={() => void load()}>{t("Manage reminder")}</button>}
    {error && <p role="alert" className="text-fail">{error}</p>}
  </TurnCard>;
}

export function ReminderReceipts({ entries, density }: { entries: readonly ThreadEntry[]; density: CardDensity }) {
  return <>{receipts(entries).map((r) => <ReceiptCard key={r.id} receipt={r} density={density} />)}</>;
}
