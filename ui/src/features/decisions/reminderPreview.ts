import { clockInZone } from "../../lib/timeZone";
import { isolate, visible, type ReminderInput } from "./stagedWrite";

const DAY = 86_400_000;
const WEEK = 7 * DAY;

export function ticketReminderCondition(
  when: { issueId: string; toStatus: string },
  t: (english: string) => string,
): string {
  return t("When {ticket} next moves to {status}").replace(/\{(ticket|status)\}/g, (_, field) =>
    isolate(field === "ticket" ? visible(when.issueId) : t(visible(when.toStatus))),
  );
}

/** Preview the edited wall-clock schedule; the host validates it again at approval. */
export function reminderNextOccurrence(draft: ReminderInput, now: number): number | null {
  if ("when" in draft) return null;
  const { timezone } = draft;
  if (!timezone || timezone.length > 100 || /^[+-]/.test(timezone)) return null;
  if ("at" in draft) {
    const match = /^(\d{4}-\d\d-\d\d)T(\d\d:\d\d)(?:Z|[+-]\d\d:\d\d)$/.exec(draft.at);
    const instant = Date.parse(draft.at);
    if (!match || !(instant > now)) return null;
    const clock = clockInZone(instant / 1000, timezone);
    return clock?.day === match[1] && clock.time === match[2] ? instant / 1000 : null;
  }
  const toWall = (ms: number) => {
    const clock = clockInZone(ms / 1000, timezone);
    return clock ? Date.parse(`${clock.day}T${clock.time}Z`) : NaN;
  };
  const day = new Date(toWall(now));
  if (!Number.isFinite(day.getTime())) return null;
  day.setUTCDate(day.getUTCDate() + ((draft.weekday - day.getUTCDay() + 7) % 7));
  day.setUTCHours(draft.hour, draft.minute, 0, 0);
  // Sample both offsets around the wall time, verify the round-trip, and pick
  // the first future instant inside a fold. A missing clock time skips that week.
  for (let wall = day.getTime(), end = wall + 2 * WEEK; wall <= end; wall += WEEK) {
    let next = Infinity;
    for (const sample of [wall - DAY, wall + DAY]) {
      const instant = wall - (toWall(sample) - sample);
      if (instant > now && instant < next && toWall(instant) === wall) next = instant;
    }
    if (next < Infinity) return next / 1000;
  }
  return null;
}
