import { createContext, useContext, useEffect, useRef, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { clockInZone, fmtInZone } from "../../lib/timeZone";
import type { ReminderSchedule, Routine } from "../../lib/types";
import { TurnCard, type CardDensity } from "../../ui/TurnCard";
import { routinesApi } from "../agents/routinesApi";
import { ticketReminderCondition } from "../decisions/reminderPreview";
import { parseToolCall } from "./turnCards";
import { toolSteps, type ThreadEntry } from "./thread";

type Receipt = { id: string; text: string; next_due_at: number | null; timezone: string | null; when?: { kind: "ticket_status"; issueId: string; toStatus: string }; already_at_target?: boolean };

export const PrivateRemindersContext = createContext<ReadonlyMap<string, string> | null>(null);
const NO_DELIVERIES: ReadonlyMap<string, string> = new Map();

function deliveredReminderId(entry: ThreadEntry) {
  return entry.role === "system" && entry.kind === "reminder"
    ? entry.message?.match(/^(rtn_[a-f0-9]{32}):\S+$/)?.[1]
    : undefined;
}

export function reminderDeliveryVersions(entries: readonly ThreadEntry[]): ReadonlyMap<string, string> {
  let delivered: Map<string, string> | undefined;
  for (const entry of entries) {
    const id = deliveredReminderId(entry);
    if (id && entry.message) (delivered ??= new Map()).set(id, entry.message);
  }
  return delivered ?? NO_DELIVERIES;
}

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

function draftSchedule(schedule: ReminderSchedule | undefined): ReminderSchedule | null {
  return schedule && "at" in schedule ? { ...schedule, at: schedule.at.slice(0, 16) } : schedule ?? null;
}

function canRepeat(state: Routine["reminder_state"]): boolean {
  return state === "posted" || state === "posted_late" || state === "missed" || state === "failed";
}

async function repeatRequest(routineId: string, schedule: ReminderSchedule): Promise<{ key: string; id: string } | null> {
  // Serialize explicit fields in a stable order; only the digest reaches storage.
  const normalized = "when" in schedule
    ? [schedule.text, "ticket_status", schedule.when.issueId, schedule.when.toStatus]
    : "at" in schedule
      ? [schedule.text, schedule.timezone, schedule.at]
      : [schedule.text, schedule.timezone, schedule.weekday, schedule.hour, schedule.minute];
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify([routineId, normalized])));
  const key = `cadence-reminder-repeat:${Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
  const storage = window.localStorage;
  let id = storage.getItem(key);
  if (id && !/^[a-f0-9]{32}$/.test(id)) throw new Error("Invalid reminder request");
  if (!id && "at" in schedule && Date.parse(schedule.at) <= Date.now()) return null;
  if (!id) {
    id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");
    storage.setItem(key, id);
    if (storage.getItem(key) !== id) throw new Error("Reminder request storage unavailable");
  }
  return { key, id };
}

function clearRepeatRequest(request: { key: string; id: string }) {
  const storage = window.localStorage;
  if (storage.getItem(request.key) === request.id) storage.removeItem(request.key);
}

export function ReminderControls({ routine, onChange, startEditing = false, refreshing = false }: {
  routine: Routine;
  onChange?: (routine: Routine, action: "edit" | "cancel" | "restore" | "repeat") => void;
  startEditing?: boolean;
  refreshing?: boolean;
}) {
  const t = useTranslate();
  const [draft, setDraft] = useState(() => startEditing ? draftSchedule(routine.reminder_schedule) : null);
  const [draftRepeat, setDraftRepeat] = useState(startEditing);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  if (!routine.reminder_state || !routine.reminder_schedule) return null;
  const state = routine.reminder_state;
  const active = state === "scheduled" || state === "waiting";
  const completed = canRepeat(state);
  const locked = busy || refreshing || state === "posting";
  const showDraft = draft && draftRepeat === completed && (active || completed || state === "posting");
  const openDraft = () => {
    setDraftRepeat(completed);
    setDraft(draftSchedule(routine.reminder_schedule));
    setError(null);
  };
  const act = async (action: "edit" | "cancel" | "restore" | "repeat", schedule?: ReminderSchedule) => {
    if (locked) return;
    setBusy(true); setError(null); setNotice(null);
    try {
      let request: { key: string; id: string } | undefined;
      if (action === "repeat" && schedule) {
        try {
          const priorOrNew = await repeatRequest(routine.id, schedule);
          if (priorOrNew === null) { setError(t("Choose a future date and time.")); return; }
          request = priorOrNew;
        } catch {
          throw new Error(t("Cannot safely save this request. Check browser storage and try again."));
        }
      }
      const response = await routinesApi.update(routine.id, { reminder: { action, ...(schedule ? { schedule } : {}), ...(request ? { request_id: request.id } : {}) } })
        .catch((error: unknown) => {
          if (request && error instanceof ApiError && error.status === 409 && error.code === "reminder_cancelled") return null;
          throw error;
        });
      if (response && (response.ok !== true || !response.routine)) throw new Error(t("The result could not be confirmed. Check again before making another change."));
      if (request) {
        try {
          clearRepeatRequest(request);
        } catch {
          throw new Error(t("Cannot safely save this request. Check browser storage and try again."));
        }
      }
      if (response) onChange?.(response.routine, action);
      setDraft(null);
      setNotice(t(action === "repeat"
        ? response?.routine.reminder_state === "scheduled" || response?.routine.reminder_state === "waiting"
          ? "A new reminder was scheduled."
          : "The previous reminder request is no longer scheduled. You can set another reminder."
        : action === "cancel" ? "Reminder cancelled." : action === "restore" ? "Reminder restored." : "Reminder updated."));
    } catch (e) { setError(e instanceof Error ? e.message : t("Could not update reminder.")); }
    finally { setBusy(false); }
  };
  return <div className="space-y-2" data-reminder-controls>
    <div className="flex flex-wrap gap-2">
      {active && <><button type="button" className="lnk" disabled={locked} onClick={openDraft}>{t("Edit")}</button><button type="button" className="lnk" disabled={locked} onClick={() => void act("cancel")}>{t("Cancel reminder")}</button></>}
      {state === "cancelled" && <button type="button" className="lnk" disabled={locked} onClick={() => void act("restore")}>{t("Undo cancellation")}</button>}
      {completed && !showDraft && <button type="button" className="lnk" disabled={locked} onClick={openDraft}>{t("Set another reminder")}</button>}
    </div>
    {draft && showDraft && <form noValidate className="rtn-drawer-form" onSubmit={(e) => {
      e.preventDefault();
      if (!draft.text.trim() || ("when" in draft
        ? !draft.when.issueId.trim() || !draft.when.toStatus.trim()
        : !draft.timezone.trim())) {
        setError(t("Fill in the reminder and its trigger."));
        return;
      }
      if ("at" in draft) {
        const original = routine.reminder_schedule;
        const at = !completed && original && "at" in original && original.timezone === draft.timezone && original.at.slice(0, 16) === draft.at
          ? original.at
          : zonedDateTime(draft.at, draft.timezone);
        if (!at) { setError(t("Choose a valid, unambiguous date and time in this time zone.")); return; }
        if (!completed && Date.parse(at) <= Date.now()) { setError(t("Choose a future date and time.")); return; }
        void act(completed ? "repeat" : "edit", { ...draft, at });
      } else void act(completed ? "repeat" : "edit", draft);
    }}>
      <label>{t("Reminder")}<textarea className="rtn-input" required value={draft.text} onChange={(e) => setDraft({ ...draft, text: e.target.value })} /></label>
      {"when" in draft ? <><label>{t("Ticket")}<input className="rtn-input" required value={draft.when.issueId} onChange={(e) => setDraft({ ...draft, when: { ...draft.when, issueId: e.target.value } })} /></label><label>{t("Status")}<input className="rtn-input" required value={draft.when.toStatus} onChange={(e) => setDraft({ ...draft, when: { ...draft.when, toStatus: e.target.value } })} /></label></> : <><label>{t("Time zone")}<input className="rtn-input" required value={draft.timezone} onChange={(e) => setDraft({ ...draft, timezone: e.target.value })} /></label>{"at" in draft ? <label>{t("Date and time")}<input className="rtn-input" type="datetime-local" required value={draft.at} onChange={(e) => setDraft({ ...draft, at: e.target.value })} /></label> : <><label>{t("Weekday")}<select className="rtn-input" value={draft.weekday} onChange={(e) => setDraft({ ...draft, weekday: Number(e.target.value) })}>{WEEKDAYS.map((day, index) => <option key={day} value={index}>{t(day)}</option>)}</select></label><label>{t("Time")}<input className="rtn-input" type="time" required value={`${String(draft.hour).padStart(2, "0")}:${String(draft.minute).padStart(2, "0")}`} onChange={(e) => { const [hour, minute] = e.target.value.split(":").map(Number); setDraft({ ...draft, hour: hour!, minute: minute! }); }} /></label></>}</>}
      <div className="flex gap-2"><button type="submit" className="lnk" disabled={locked || (!active && !completed)}>{t(completed ? "Repeat reminder" : "Save")}</button><button type="button" className="lnk" onClick={() => setDraft(null)}>{t("Back")}</button></div>
    </form>}
    {error && <p role="alert" className="text-fail">{error}</p>}
    {notice && <p role="status">{notice}</p>}
  </div>;
}

export function ReminderDelivery({ entry, density }: { entry: ThreadEntry; density: CardDensity }) {
  const t = useTranslate();
  const privateHome = useContext(PrivateRemindersContext);
  const id = privateHome ? deliveredReminderId(entry) : undefined;
  const [routine, setRoutine] = useState<Routine | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function load() {
    if (!id || loading) return;
    setLoading(true);
    setError(null);
    try {
      const result = await routinesApi.show(id);
      if (!canRepeat(result.routine.reminder_state) || !result.routine.reminder_schedule) {
        setError(t("Manage this reminder from Reminders."));
        return;
      }
      setRoutine(result.routine);
    } catch {
      setError(t("Could not load reminder."));
    } finally {
      setLoading(false);
    }
  }
  return <TurnCard kind="reminder-delivery" label={t("Reminder")} kindLabel={t("Reminder")}
    status={{ text: t("Posted in Home"), tone: "ok" }} density={density}
    className="card chatcard" bodyClassName="chatcard-body">
    <Text text={entry.text} />
    {id && (routine
      ? <ReminderControls routine={routine} startEditing />
      : <button type="button" className="lnk" onClick={() => void load()} disabled={loading}>{t("Set another reminder")}</button>)}
    {error && <p role="alert" className="text-fail">{error}</p>}
  </TurnCard>;
}

function ReceiptCard({ receipt, density }: { receipt: Receipt; density: CardDensity }) {
  const t = useTranslate();
  const delivered = useContext(PrivateRemindersContext)?.get(receipt.id);
  const [requested, setRequested] = useState(0);
  const [snapshot, setSnapshot] = useState<{ revision: string; routine: Routine | null } | null>(null);
  const refreshedDue = useRef<number | undefined>(undefined);
  const revision = `${delivered ?? ""}/${requested}`;
  const lookup = snapshot?.revision === revision ? snapshot : null;
  const routine = lookup ? lookup.routine : snapshot?.routine;
  useEffect(() => {
    let live = true;
    let timer: number | undefined;
    let remaining = delivered ? 3 : 0;
    const refresh = () => {
      routinesApi.show(receipt.id).then((res) => {
        if (!live) return;
        setSnapshot({ revision, routine: res.routine });
        if (res.routine.reminder_state === "posting" && remaining-- > 0) {
          timer = window.setTimeout(refresh, 500);
        }
      }).catch(() => {
        if (live) setSnapshot({ revision, routine: null });
      });
    };
    refresh();
    return () => { live = false; window.clearTimeout(timer); };
  }, [receipt.id, revision, delivered]);
  const state = lookup?.routine?.reminder_state;
  const nextDue = routine?.next_due_at;
  useEffect(() => {
    if (state !== "scheduled" || !nextDue || !Number.isFinite(nextDue) || refreshedDue.current === nextDue) return;
    let timer: number | undefined;
    const scheduleRefresh = () => {
      const delay = nextDue * 1000 - Date.now();
      if (delay <= 0) {
        refreshedDue.current = nextDue;
        setRequested((n) => n + 1);
      } else {
        timer = window.setTimeout(scheduleRefresh, Math.min(delay + 1, 2_147_483_647));
      }
    };
    scheduleRefresh();
    return () => window.clearTimeout(timer);
  }, [state, nextDue]);
  const { label, tone } = state ? reminderStatus(state) : {
    label: lookup ? "Reminder status unavailable" : "Checking reminder status…",
    tone: "ink" as const,
  };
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
      <div className="turncard-field"><dt>{t(state ? "Trigger" : "Original trigger")}</dt><dd>{trigger}</dd></div>
      <div className="turncard-field"><dt>{t("Destination")}</dt><dd>{t("Private Home")}</dd></div>
    </dl>
    {state === "waiting" && receipt.already_at_target && when?.issueId === receipt.when?.issueId &&
      when?.toStatus === receipt.when?.toStatus && <p>{t("Already at this status. The reminder waits for the next change into it.")}</p>}
    {routine?.reminder_state && routine.reminder_schedule && <ReminderControls
      refreshing={!lookup}
      routine={routine}
      onChange={(next, action) => { if (action !== "repeat") setSnapshot({ revision, routine: next }); }}
    />}
    {routine && !routine.reminder_schedule && <p>{t("Reminder management is unavailable.")}</p>}
    {(state === "posting" || (state === "scheduled" && nextDue != null && nextDue > 0 && nextDue * 1000 <= Date.now())) &&
      <button type="button" className="lnk" onClick={() => setRequested((n) => n + 1)}>{t("Check status")}</button>}
    {lookup && !routine && <>
      <p role="status">{t("Could not load reminder.")}</p>
      <button type="button" className="lnk" onClick={() => setRequested((n) => n + 1)}>{t("Retry")}</button>
    </>}
  </TurnCard>;
}

export function ReminderReceipts({ entries, density }: { entries: readonly ThreadEntry[]; density: CardDensity }) {
  return <>{receipts(entries).map((r) => <ReceiptCard key={r.id} receipt={r} density={density} />)}</>;
}
