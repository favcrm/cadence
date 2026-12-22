import { fmtInZone } from "../../lib/timeZone";
import { ticketReminderCondition } from "./reminderPreview";
import type { ReminderInput } from "./stagedWrite";
import type { Attempt } from "./useDecisions";

export function StagedReviewModeToggle({
  busy,
  t,
  onSetView,
}: {
  busy: boolean;
  t: (english: string) => string;
  onSetView: (view: "overview" | "single") => void;
}) {
  return (
    <div className="dx-view-seg dx-view-seg-inline" role="group" aria-label={t("Review mode")}>
      <button
        type="button"
        className="dx-view-btn"
        data-batch-view="overview"
        aria-pressed="false"
        disabled={busy || undefined}
        onClick={() => onSetView("overview")}
      >
        {t("Group summary")}
      </button>
      <button
        type="button"
        className="dx-view-btn"
        data-batch-view="single"
        aria-pressed="true"
        onClick={() => onSetView("single")}
      >
        {t("Step 1-by-1")}
      </button>
    </div>
  );
}

export function StagedReminderForm({
  reminder,
  reminderDue,
  reminderError,
  pending,
  off,
  attempt,
  t,
  onChange,
}: {
  reminder: ReminderInput;
  reminderDue: number | null;
  reminderError: boolean;
  pending: boolean;
  off: boolean;
  attempt: Attempt | undefined;
  t: (english: string) => string;
  onChange: (draft: ReminderInput) => void;
}) {
  return (
    <section className="dx-sec rtn-drawer-form" aria-label={t("Review reminder")}>
      <h4 className="rv-h">{t("Review reminder")}</h4>
      <div className="rtn-field">
        <label htmlFor="reminder-text">{t("Reminder text")}</label>
        <textarea id="reminder-text" className="rtn-input" maxLength={2000} value={reminder.text} disabled={off} onChange={(e) => onChange({ ...reminder, text: e.target.value })} />
      </div>
      {"when" in reminder ? (
        <>
          <p className="text-label">{ticketReminderCondition(reminder.when, t)}</p>
          <p className="text-label">{t("Once")}</p>
          {reminder.already_at_target && <p className="text-label">{t("Already at this status. The reminder waits for the next change into it.")}</p>}
        </>
      ) : (<>
      <div className="rtn-field">
        <label htmlFor="reminder-zone">{t("Timezone (IANA)")}</label>
        <input id="reminder-zone" className="rtn-input" value={reminder.timezone} disabled={off} onChange={(e) => onChange({ ...reminder, timezone: e.target.value })} />
      </div>
      {"at" in reminder ? (
        <div className="rtn-field">
          <label htmlFor="reminder-at">{t("Date and time with offset")}</label>
          <input id="reminder-at" className="rtn-input" value={reminder.at} disabled={off} onChange={(e) => onChange({ ...reminder, at: e.target.value })} aria-describedby="reminder-at-hint" />
          <small id="reminder-at-hint">{t("Use ISO local time with an explicit offset, for example 2030-02-01T09:00+08:00.")}</small>
        </div>
      ) : (
        <>
          <div className="rtn-field">
            <label htmlFor="reminder-day">{t("Every week on")}</label>
            <select id="reminder-day" className="rtn-input" value={reminder.weekday} disabled={off} onChange={(e) => onChange({ ...reminder, weekday: Number(e.target.value) })}>
              {["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"].map((day, i) => <option key={day} value={i}>{t(day)}</option>)}
            </select>
          </div>
          <div className="rtn-field">
            <label htmlFor="reminder-time">{t("Time")}</label>
            <input id="reminder-time" type="time" className="rtn-input" value={`${String(reminder.hour).padStart(2, "0")}:${String(reminder.minute).padStart(2, "0")}`} disabled={off} onChange={(e) => {
              const match = /^(\d\d):(\d\d)$/.exec(e.target.value);
              if (match) onChange({ ...reminder, hour: Number(match[1]), minute: Number(match[2]) });
            }} />
          </div>
        </>
      )}
      </>)}
      <p className="text-label">
        {t("Delivers to this private chat.")}
      </p>
      {pending && !("when" in reminder) && (
        <p className="text-label" role="status">
          {reminderDue === null
            ? t("Enter a valid future schedule to preview the next occurrence.")
            : <>{t("Next occurrence:")} {fmtInZone(reminderDue, reminder.timezone)} ({reminder.timezone})</>}
        </p>
      )}
      {reminderError && <p className="text-label text-fail" role="alert">{t("when" in reminder ? "Enter reminder text." : "Enter reminder text and a valid IANA timezone. A one-time reminder must be in the future and its offset must match that timezone.")}</p>}
      {!reminderError && attempt?.phase === "refused" && (
        <p className="text-label text-fail" role="alert">{t(attempt.message)}</p>
      )}
    </section>
  );
}
