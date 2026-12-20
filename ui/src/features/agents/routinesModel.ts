import { fmtTime } from "../../lib/fmt";
import { fmtInZone, sameDayClock } from "../../lib/timeZone";
import type { Routine } from "../../lib/types";
import { ticketReminderCondition } from "../decisions/reminderPreview";
import { reminderStatus } from "../home/ReminderCard";

export const HH_MM_RE = /^([01]\d|2[0-3]):[0-5]\d$/;

export type FrequencyPreset = "daily" | "weekdays" | "weekly" | "hourly" | "heartbeat" | "custom";

export const PRESET_CRON: Record<Exclude<FrequencyPreset, "hourly" | "heartbeat" | "custom">, string> = {
  daily: "0 9 * * *",
  weekdays: "0 9 * * 1-5",
  weekly: "0 9 * * 1",
};

export const isEventReminder = (r: Routine): boolean =>
  r.target_kind === "reminder" && r.trigger_kind === "event";

export function statusMeta(r: Routine): { label: string; tone: "ok" | "warn" | "ink" } {
  if (r.reminder_state) return reminderStatus(r.reminder_state);
  if (isEventReminder(r)) {
    switch (r.event_state) {
      case "waiting": return { label: "Waiting for event", tone: "ok" };
      case "delivering": return { label: "Delivering", tone: "warn" };
      case "completed": return { label: "Completed", tone: "ink" };
      case "stopped": return { label: "Stopped", tone: "ink" };
      default: return { label: "Unknown", tone: "warn" };
    }
  }
  if (r.target_kind === "reminder" && r.once_at && r.next_due_at === null && r.last_run_state !== null) {
    if (r.last_run_state === "completed") return { label: "Completed", tone: "ink" };
    if (r.last_run_state === "expired") return { label: "Expired", tone: "ink" };
  }
  switch (r.status) {
    case "on":
      return { label: "On", tone: "ok" };
    case "waiting_approval":
      return { label: "Waiting for you", tone: "warn" };
    case "repoint_required":
      return { label: "Choose thread", tone: "warn" };
    default:
      return { label: "Paused", tone: "ink" };
  }
}

export function reminderOutcome(state: string | null): string {
  switch (state) {
    case "completed": return "Delivered";
    case "expired": return "Expired";
    case "destination_missing": return "Private destination unavailable";
    case "source_unavailable": return "Ticket unavailable";
    case null: return "Not yet delivered";
    default: return state;
  }
}

/** A preset's text with its 09:00 replaced by the viewer's clock, when the run keeps its day. */
export function presetSummary(r: Routine, text: string, tz: string, viewer: string): string {
  if (viewer !== tz && r.next_due_at) {
    const clock = sameDayClock(r.next_due_at, tz, viewer);
    if (clock) return `${text.replace("09:00", clock.time)} ${clock.label}`;
  }
  return `${text} (${tz})`;
}

/** The schedule in the viewer's zone, labelled; a stored zone is never rewritten. */
export function scheduleSummary(r: Routine, t: (s: string) => string, viewer: string): string {
  if (isEventReminder(r)) {
    return r.when?.kind === "ticket_status"
      ? `${t("Once")} · ${ticketReminderCondition(r.when, t)}`
      : t("Event details unavailable");
  }
  if (r.target_kind === "reminder") {
    const due = r.once_at ?? r.next_due_at;
    const zone = r.timezone ?? "UTC";
    return due ? `${r.once_at ? t("Once") : t("Next occurrence")} · ${fmtInZone(due, zone) ?? fmtTime(due)} (${zone})` : `${t("No upcoming occurrence")} (${zone})`;
  }
  if (r.trigger_kind === "event") {
    return `${t("On event:")} ${r.event_source ?? t("event")}`;
  }
  const tz = r.timezone ?? "UTC";
  if (r.cron === "0 9 * * *") return presetSummary(r, t("Every day · 09:00"), tz, viewer);
  if (r.cron === "0 9 * * 1-5") return presetSummary(r, t("Weekdays · 09:00"), tz, viewer);
  if (r.cron === "0 9 * * 1") return presetSummary(r, t("Weekly · Mon 09:00"), tz, viewer);
  if (r.cron) return `${r.cron} (${tz})`;
  if (r.interval_mins) {
    if (
      r.inputs?.preset === "heartbeat" ||
      r.inputs?.notify_mode === "changes_only" ||
      r.inputs?.notify_mode === "escalations_only"
    ) {
      const hours = r.active_hours ? ` · ${r.active_hours.start}-${r.active_hours.end}` : "";
      return `${t("Silent Heartbeat")} · ${t("Every")} ${r.interval_mins}m (${tz}${hours})`;
    }
    return `${t("Every")} ${r.interval_mins}m (${tz})`;
  }
  return tz;
}

export function targetSummary(r: Routine, t: (s: string) => string): string {
  if (r.target_kind === "reminder") return t("Private reminder");
  if (r.target_kind === "script_then_markdown") {
    return `${t("Custom script")} → ${t("Playbook (.md)")}`;
  }
  if (r.target_kind === "script") {
    return t("Custom script");
  }
  return t("Playbook (.md)");
}

export function routineTitle(r: Routine, t: (s: string) => string): string {
  return r.target_kind === "reminder" && r.name === "Reminder" ? t("Reminder") : r.name;
}

export function targetPathLabel(r: Routine): string {
  if (r.target_kind === "reminder") return r.reminder_text ?? "";
  if (r.target_kind === "script_then_markdown") {
    return `${r.script_path ?? ""} → ${r.markdown_path ?? ""}`;
  }
  return r.markdown_path ?? r.script_path ?? "";
}
