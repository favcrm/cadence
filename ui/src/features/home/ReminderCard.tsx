import { createContext, useContext, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { ApiError } from "../../lib/apiError";
import { useLocaleTag, useTranslate, type Locale } from "../../lib/locale";
import { clockInZone, validZone, zoneOptions } from "../../lib/timeZone";
import { useVisiblePoll } from "../../lib/useVisiblePoll";
import type { ReminderSchedule, Routine } from "../../lib/types";
import Button from "../../ui/Button";
import { DateCalendarInput } from "../../ui/DateCalendarInput";
import { IconBell, IconCalendar, IconCheck, IconEdit } from "../../ui/icons";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import { routinesApi } from "../agents/routinesApi";
import { ticketReminderCondition } from "../decisions/reminderPreview";
import { parseToolCall } from "./turnCards";
import { toolSteps, type ThreadEntry } from "./thread";
import "../agents/routines.css";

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

function reminderTime(seconds: number, zone: string | null, locale: Locale) {
  const timeZone = zone && validZone(zone) ? zone : "UTC";
  const language = locale === "en" ? "en-HK" : locale;
  const date = new Date(seconds * 1000);
  if (!Number.isFinite(date.getTime())) return null;
  const day = date.toLocaleDateString(language, { timeZone, day: "numeric", month: "short", year: "numeric" });
  const time = date.toLocaleTimeString(language, { timeZone, hour: "numeric", minute: "2-digit", hour12: true, timeZoneName: "short" });
  return `${day} · ${locale === "en" ? time.toUpperCase() : time}`;
}

function draftSchedule(schedule: ReminderSchedule | undefined): ReminderSchedule | null {
  return schedule && "at" in schedule ? { ...schedule, at: schedule.at.slice(0, 16) } : schedule ?? null;
}

function canRepeat(state: Routine["reminder_state"]): boolean {
  return state === "posted" || state === "posted_late" || state === "missed" || state === "failed";
}

function scheduleFields(schedule: ReminderSchedule) {
  return "when" in schedule
    ? [schedule.text, "ticket_status", schedule.when.issueId, schedule.when.toStatus]
    : "at" in schedule
      ? [schedule.text, schedule.timezone, schedule.at]
      : [schedule.text, schedule.timezone, schedule.weekday, schedule.hour, schedule.minute];
}

async function repeatRequest<T>(routineId: string, schedule: ReminderSchedule, send: (id: string) => Promise<T>, storageError: string): Promise<{ result: T } | null> {
  // Serialize explicit fields in a stable order; only the digest reaches storage.
  const normalized = scheduleFields(schedule);
  let key: string;
  let locks: LockManager;
  let storage: Storage;
  try {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify([routineId, normalized])));
    key = `cadence-reminder-repeat:${Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
    locks = navigator.locks;
    if (!locks) throw new Error();
    storage = window.localStorage;
  } catch {
    throw new Error(storageError);
  }
  const result = await locks.request(`${key}:inflight`, { mode: "shared" }, async () => {
    let id: string | null;
    try {
      id = await locks.request(key, () => {
        let stored = storage.getItem(key);
        if (stored && !/^[a-f0-9]{32}$/.test(stored)) throw new Error();
        if (!stored && "at" in schedule && Date.parse(schedule.at) <= Date.now()) return null;
        if (!stored) {
          stored = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");
          storage.setItem(key, stored);
          if (storage.getItem(key) !== stored) throw new Error();
        }
        return stored;
      });
    } catch {
      throw new Error(storageError);
    }
    if (!id) return null;
    return { id, value: await send(id) };
  });
  if (!result) return null;
  // Never queue an exclusive cleanup in front of later overlapping attempts.
  // If the last attempt loses its reply, leave the ID for reconciliation.
  try {
    await locks.request(`${key}:inflight`, { ifAvailable: true }, (lock) => {
      if (lock && storage.getItem(key) === result.id) storage.removeItem(key);
    });
  } catch {
    throw new Error(storageError);
  }
  return { result: result.value };
}

// Replacing or disabling a focused button can leave focus on the document.
function canFocusReminder(container: HTMLElement | null): container is HTMLElement {
  return !!container && (document.activeElement === document.body || container.contains(document.activeElement));
}

export function ReminderControls({ routine, children, onChange, startEditing = false, refreshing = false, card }: {
  card?: { density: CardDensity; status: CardStatus; checkStatus?: () => void };
  routine: Routine | null | undefined;
  children: ReactNode;
  onChange?: (routine: Routine | null, action: "edit" | "cancel" | "restore" | "repeat") => void;
  startEditing?: boolean;
  refreshing?: boolean;
}) {
  const t = useTranslate();
  const [draft, setDraft] = useState(() => startEditing ? draftSchedule(routine?.reminder_schedule) : null);
  const [draftRepeat, setDraftRepeat] = useState(startEditing);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ text: string; state: Routine["reminder_state"] } | null>(null);
  const fieldId = useId();
  const hasZone = draft !== null && "timezone" in draft;
  const zoneSuggestions = useMemo(() => hasZone
    ? zoneOptions(null).map(({ value }) => <option key={value} value={value} />)
    : null, [hasZone]);
  const controls = useRef<HTMLElement>(null);
  const [editSource, setEditSource] = useState<ReminderSchedule>();
  const returnFocus = useRef(false);
  const state = routine?.reminder_state;
  const active = state === "scheduled" || state === "waiting";
  const completed = canRepeat(state);
  const locked = busy || refreshing || state === "posting";
  const saved = routine?.reminder_schedule;
  const showDraft = !!draft && !!saved && (state === "posting" || (draftRepeat === completed && (active || completed)));
  const changedElsewhere = useMemo(() => {
    if (!editSource || !saved || editSource === saved) return false;
    const current = scheduleFields(saved);
    const original = scheduleFields(editSource);
    return original.length !== current.length || original.some((field, i) => field !== current[i]);
  }, [editSource, saved]);
  useEffect(() => {
    if (!showDraft) return;
    const editor = controls.current;
    if (!canFocusReminder(editor)) return;
    editor.querySelector("textarea")?.focus();
    // Expanding a short receipt can leave Save behind the chat composer.
    editor.scrollIntoView({ block: "nearest" });
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (editor.contains(document.activeElement)) editor.scrollIntoView({ block: "nearest" });
    });
    observer.observe(editor);
    return () => observer.disconnect();
  }, [showDraft]);
  useEffect(() => {
    if (!returnFocus.current || locked) return;
    returnFocus.current = false;
    if (canFocusReminder(controls.current)) {
      controls.current.querySelector<HTMLButtonElement>("[data-reminder-actions] button:not(.btn-ghost)")?.focus();
    }
  }, [showDraft, locked]);
  if (!card && (!routine?.reminder_schedule || !state)) return children;
  const closeDraft = () => {
    returnFocus.current = true;
    setDraft(null);
    setEditSource(undefined);
    setError(null);
  };
  const openDraft = () => {
    setDraftRepeat(completed);
    setEditSource(completed ? undefined : saved);
    // A due reminder can finish mid-edit. Only the explicit Repeat action
    // carries that unsaved draft forward; never submit it as a stale Edit.
    setDraft(completed && draft ? draft : draftSchedule(saved));
    setError(null);
    setNotice(null);
  };
  const act = async (action: "edit" | "cancel" | "restore" | "repeat", schedule?: ReminderSchedule) => {
    if (locked || !routine?.reminder_schedule || (action === "edit" && changedElsewhere)) return;
    setBusy(true); setError(null); setNotice(null);
    try {
      const update = (requestId?: string) => routinesApi.update(routine.id, { reminder: { action, ...(schedule ? { schedule } : {}), ...(requestId ? { request_id: requestId } : {}) } })
        .catch((error: unknown) => {
          if (requestId && error instanceof ApiError && error.status === 409 && error.code === "reminder_cancelled") return null;
          throw error;
        })
        .then((response) => {
          if (response && (response.ok !== true || !response.routine)) throw new Error(t("The result could not be confirmed. Check again before making another change."));
          return response;
        });
      let response: { ok: boolean; routine: Routine } | null;
      if (action === "repeat" && schedule) {
        const attempt = await repeatRequest(routine.id, schedule, update, t("Cannot safely save this request. Check browser storage and try again."));
        if (attempt === null) { setError(t("Choose a future date and time.")); return; }
        response = attempt.result;
      } else {
        response = await update();
      }
      onChange?.(response?.routine ?? routine, action);
      // Undo may resume a draft suspended by a cancellation in another tab.
      if (action !== "restore" || !draft) closeDraft();
      const text = t(action === "repeat"
        ? response?.routine.reminder_state === "scheduled" || response?.routine.reminder_state === "waiting"
          ? "A new reminder was scheduled."
          : "The previous reminder request is no longer scheduled. You can set another reminder."
        : action === "cancel" ? "Reminder cancelled." : action === "restore" ? "Reminder restored." : "Reminder updated.");
      setNotice({ text, state: action === "repeat" ? state : response?.routine.reminder_state });
    } catch (e) {
      if (action !== "repeat") onChange?.(null, action);
      setError(e instanceof Error ? e.message : t("Could not update reminder."));
    }
    finally { setBusy(false); }
  };
  const title = t(draftRepeat ? "Repeat reminder" : "Edit reminder");
  const cancelled = state === "cancelled";
  const cancel = active && <Button variant="ghost" aria-label={t("Cancel reminder")} disabled={locked} onClick={() => void act("cancel")}>
    {card ? t("Cancel") : t("Cancel reminder")}
  </Button>;
  const actions = !showDraft && routine?.reminder_schedule && (active || completed || cancelled) && (
    <div data-reminder-actions className={card ? "flex max-w-full flex-wrap justify-end gap-2" : "flex flex-wrap gap-2 border-t border-ink-700 pt-3"}>
      {active && <>
        {card && cancel}
        <Button icon={<IconEdit />} disabled={locked} onClick={openDraft}>{t("Edit")}</Button>
        {!card && cancel}
      </>}
      {cancelled && <Button aria-label={t("Undo cancellation")} disabled={locked} onClick={() => void act("restore")}>{t(card ? "Undo" : "Undo cancellation")}</Button>}
      {completed && <Button disabled={locked} onClick={openDraft}>{t("Set another reminder")}</Button>}
    </div>
  );
  const body = <>
    {!showDraft && children}
    {draft && showDraft && <form noValidate aria-label={title} className="rtn-drawer-form rtn-reminder-form" onSubmit={(e) => {
      e.preventDefault();
      if (!draft.text.trim() || ("when" in draft
        ? !draft.when.issueId.trim() || !draft.when.toStatus.trim()
        : !draft.timezone.trim())) {
        setError(t("Fill in the reminder and its trigger."));
        return;
      }
      if ("at" in draft) {
        const original = routine?.reminder_schedule;
        const at = !completed && original && "at" in original && original.timezone === draft.timezone && original.at.slice(0, 16) === draft.at
          ? original.at
          : zonedDateTime(draft.at, draft.timezone);
        if (!at) { setError(t("Choose a valid, unambiguous date and time in this time zone.")); return; }
        if (!completed && Date.parse(at) <= Date.now()) { setError(t("Choose a future date and time.")); return; }
        void act(completed ? "repeat" : "edit", { ...draft, at });
      } else void act(completed ? "repeat" : "edit", draft);
    }}>
      <h3 className="flex items-center gap-2 text-section font-semibold">
        <IconBell className="text-accent" size={18} />{title}
      </h3>
      {state === "posting" && <p role="status" className="text-warn">{t("Posting")}</p>}
      <label className="rtn-field">
        <span className="rtn-field-label">{t("Reminder text")}</span>
        <textarea className="rtn-input" rows={2} required value={draft.text} onChange={(e) => setDraft({ ...draft, text: e.target.value })} />
      </label>
      <div className="rtn-reminder-fields">
        {"when" in draft ? <>
          <label className="rtn-field">
            <span className="rtn-field-label">{t("Ticket")}</span>
            <input className="rtn-input" required value={draft.when.issueId} onChange={(e) => setDraft({ ...draft, when: { ...draft.when, issueId: e.target.value } })} />
          </label>
          <label className="rtn-field">
            <span className="rtn-field-label">{t("Status")}</span>
            <input className="rtn-input" required value={draft.when.toStatus} onChange={(e) => setDraft({ ...draft, when: { ...draft.when, toStatus: e.target.value } })} />
          </label>
        </> : <>
          {"at" in draft ? <>
            <div className="rtn-field">
              <label htmlFor={`${fieldId}-date`}>{t("Date")}</label>
              <DateCalendarInput
                id={`${fieldId}-date`}
                mode="date"
                required
                timeZone={draft.timezone}
                // Replaying a lost repeat response can require reselecting an elapsed day.
                disablePast={!draftRepeat}
                value={draft.at.slice(0, 10)}
                onChange={(day) => setDraft({ ...draft, at: day + draft.at.slice(10) })}
              />
            </div>
            <label className="rtn-field">
              <span className="rtn-field-label">{t("Time")}</span>
              <input className="rtn-input" type="time" required value={draft.at.slice(11)}
                onChange={(e) => setDraft({ ...draft, at: draft.at.slice(0, 11) + e.target.value })} />
            </label>
          </> : <>
            <label className="rtn-field">
              <span className="rtn-field-label">{t("Weekday")}</span>
              <select className="rtn-input" value={draft.weekday} onChange={(e) => setDraft({ ...draft, weekday: Number(e.target.value) })}>
                {WEEKDAYS.map((day, index) => <option key={day} value={index}>{t(day)}</option>)}
              </select>
            </label>
            <label className="rtn-field">
              <span className="rtn-field-label">{t("Time")}</span>
              <input className="rtn-input" type="time" required
                value={`${String(draft.hour).padStart(2, "0")}:${String(draft.minute).padStart(2, "0")}`}
                onChange={(e) => {
                  const [hour, minute] = e.target.value.split(":").map(Number);
                  setDraft({ ...draft, hour: hour!, minute: minute! });
                }}
              />
            </label>
          </>}
          <div className="rtn-field rtn-reminder-zone">
            <label htmlFor={`${fieldId}-zone`}>{t("Time zone")}</label>
            <input id={`${fieldId}-zone`} className="rtn-input" list={`${fieldId}-zones`}
              required autoComplete="off" spellCheck={false} autoCapitalize="none"
              value={draft.timezone} onChange={(e) => setDraft({ ...draft, timezone: e.target.value })} />
            <datalist id={`${fieldId}-zones`}>{zoneSuggestions}</datalist>
          </div>
        </>}
      </div>
      {changedElsewhere && <p role="alert" className="text-warn">{t("This reminder changed elsewhere. Go back and reopen it before saving.")}</p>}
      <div className="rtn-reminder-footer">
        <Button variant="ghost" disabled={busy} onClick={closeDraft}>{t("Back")}</Button>
        <Button type="submit" variant="primary" icon={<IconCheck />} loading={busy} disabled={locked || changedElsewhere || (!active && !completed)}>{t(completed ? "Repeat reminder" : "Save")}</Button>
      </div>
    </form>}
    {card?.checkStatus && <button type="button" className="lnk justify-self-start" disabled={busy} onClick={card.checkStatus}>{t("Check status")}</button>}
    {error && <p role="alert" className="text-fail">{error}</p>}
    {notice && notice.state === state && <p role="status" className={card && !draftRepeat ? "sr-only" : "text-secondary text-ink-400"}>{notice.text}</p>}
  </>;
  const inlineActions = (active || cancelled) && actions;
  if (card) return <TurnCard
    ref={controls} data-reminder-controls data-reminder-receipt kind="reminder" label={t("Reminder")}
    density={card.density} className="card chatcard w-full border border-ink-700" bodyClassName="chatcard-body"
    icon={showDraft ? undefined : <IconBell />} kindLabel={showDraft ? undefined : t("Reminder")}
    status={showDraft ? undefined : card.status} footer={completed ? actions : null}
  >
    {inlineActions ? <div className="flex flex-wrap items-center justify-end gap-3">
      <div className="min-w-0 grow basis-60 space-y-1">{body}</div>
      {inlineActions}
    </div> : body}
  </TurnCard>;
  return <div ref={(node) => { controls.current = node; }} className="space-y-3 min-w-0" data-reminder-controls>
    {body}{actions}
  </div>;
}

export function ReminderDelivery({ entry, density }: { entry: ThreadEntry; density: CardDensity }) {
  const t = useTranslate();
  const privateHome = useContext(PrivateRemindersContext);
  const id = privateHome ? deliveredReminderId(entry) : undefined;
  const message = <Text text={entry.text} />;
  return <TurnCard kind="reminder-delivery" label={t("Reminder")} kindLabel={t("Reminder")}
    status={{ text: t("Posted in Home"), tone: "ok" }} density={density}
    className="card chatcard" bodyClassName="chatcard-body">
    {id ? <DeliveryActions key={id} id={id}>{message}</DeliveryActions> : message}
  </TurnCard>;
}

// Losing the private Home binding discards the editor and any pending lookup.
function DeliveryActions({ id, children }: { id: string; children: ReactNode }) {
  const t = useTranslate();
  const [routine, setRoutine] = useState<Routine | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function load() {
    if (loading) return;
    setLoading(true);
    setError(null);
    try {
      const result = await routinesApi.show(id);
      if (result.routine.id !== id || !canRepeat(result.routine.reminder_state) || !result.routine.reminder_schedule) {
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
  if (routine) return <ReminderControls routine={routine} startEditing>{children}</ReminderControls>;
  return <>
    {children}
    <Button onClick={() => void load()} disabled={loading}>{t("Set another reminder")}</Button>
    {error && <p role="alert" className="text-fail">{error}</p>}
  </>;
}

function ReceiptCard({ receipt, density }: { receipt: Receipt; density: CardDensity }) {
  const t = useTranslate();
  const delivered = useContext(PrivateRemindersContext)?.get(receipt.id);
  const locale = useLocaleTag();
  const [requested, setRequested] = useState(0);
  const [snapshot, setSnapshot] = useState<{ revision: string; routine: Routine | null } | null>(null);
  const refreshedDue = useRef<number | undefined>(undefined);
  const generation = useRef(0);
  const revision = `${delivered ?? ""}/${requested}`;
  const currentRevision = useRef(revision);
  currentRevision.current = revision;
  const lookup = snapshot?.revision === revision ? snapshot : null;
  const routine = snapshot?.routine;
  // A different tab can edit, cancel or restore without adding a chat entry.
  // Use the same revision fence as delivery updates, not a second polling loop.
  const recheck = () => {
    generation.current++;
    setRequested((n) => n + 1);
  };
  useVisiblePoll(!canRepeat(routine?.reminder_state), null, recheck);
  useEffect(() => {
    let live = true;
    let timer: number | undefined;
    const started = generation.current;
    let remaining = delivered ? 3 : 0;
    const refresh = () => {
      routinesApi.show(receipt.id).then((res) => {
        if (!live || started !== generation.current || currentRevision.current !== revision) return;
        setSnapshot({ revision, routine: res.routine });
        if (res.routine.reminder_state === "posting" && remaining-- > 0) {
          timer = window.setTimeout(refresh, 500);
        }
      }).catch(() => {
        if (live && started === generation.current && currentRevision.current === revision) setSnapshot({ revision, routine: null });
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
  const date = useMemo(() => due !== null && !when && !(schedule && "weekday" in schedule)
    ? reminderTime(due, zone, locale) : null, [due, zone, locale, when, schedule]);
  const trigger = when ? ticketReminderCondition(when, t)
    : schedule && "weekday" in schedule
      ? `${t("Weekly")} · ${t(WEEKDAYS[schedule.weekday] ?? "")} ${String(schedule.hour).padStart(2, "0")}:${String(schedule.minute).padStart(2, "0")} (${schedule.timezone})`
      : date ?? t("No upcoming occurrence");
  const canCheck = state === "posting" || (state === "scheduled" && nextDue != null && nextDue > 0 && nextDue * 1000 <= Date.now())
    || (lookup && routine && !schedule);
  return <ReminderControls
    card={{ density, status: { text: t(label), tone: tone === "ink" ? "muted" : tone }, checkStatus: canCheck ? recheck : undefined }}
    refreshing={!lookup}
    routine={routine}
    onChange={recheck}
  >
    <div className="min-w-0 space-y-1">
      <div className={state === "cancelled" ? "text-secondary text-ink-400" : "turncard-title"}><Text text={schedule?.text ?? receipt.text} /></div>
      <p className="flex items-start gap-1.5 text-secondary text-ink-400">
        {!when && state !== "cancelled" && <IconCalendar size={14} className="mt-0.5 shrink-0" />}
        <span className="min-w-0 break-words" title={zone ?? undefined}>
          {lookup && !state && <>{t("Original trigger")}: </>}{trigger}
          {date && zone && <span className="sr-only"> ({zone})</span>}
        </span>
      </p>
      <span className="sr-only">{t("Private Home")}</span>
    </div>
    {state === "waiting" && receipt.already_at_target && when?.issueId === receipt.when?.issueId &&
      when?.toStatus === receipt.when?.toStatus && <p>{t("Already at this status. The reminder waits for the next change into it.")}</p>}
    {routine && !routine.reminder_schedule && <p>{t("Reminder management is unavailable.")}</p>}
    {lookup && !routine && <>
      <p role="status">{t("Could not load reminder.")}</p>
      <button type="button" className="lnk" onClick={() => setRequested((n) => n + 1)}>{t("Retry")}</button>
    </>}
  </ReminderControls>;
}

export function ReminderReceipts({ entries, density }: { entries: readonly ThreadEntry[]; density: CardDensity }) {
  const cards = receipts(entries);
  if (!cards.length) return null;
  return <div className="turn-artifacts turn-reminders">
    {cards.map((r) => <div key={r.id}><ReceiptCard receipt={r} density={density} /></div>)}
  </div>;
}
