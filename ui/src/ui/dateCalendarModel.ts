/**
 * Pure calendar & time-picker model for DateCalendarInput (CAD-2970).
 * No React or DOM dependencies so UI unit tests import it directly.
 */

export type DateCalendarMode = "date" | "time" | "datetime";

export type CalendarCell = {
  iso: string;
  day: number;
  inMonth: boolean;
  disabled: boolean;
  isToday: boolean;
};

const pad2 = (n: number): string => String(n).padStart(2, "0");
const pad4 = (n: number): string => String(n).padStart(4, "0");

export function daysInMonth(year: number, month: number): number {
  if (month < 1 || month > 12) return 0;
  const leap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
  switch (month) {
    case 1:
    case 3:
    case 5:
    case 7:
    case 8:
    case 10:
    case 12:
      return 31;
    case 4:
    case 6:
    case 9:
    case 11:
      return 30;
    case 2:
      return leap ? 29 : 28;
    default:
      return 0;
  }
}

export function parseIsoDate(raw: string): { year: number; month: number; day: number } | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(raw.trim());
  if (!m) return null;
  const year = Number(m[1]);
  const month = Number(m[2]);
  const day = Number(m[3]);
  if (year < 1 || year > 9999 || month < 1 || month > 12) return null;
  const maxDay = daysInMonth(year, month);
  if (day < 1 || day > maxDay) return null;
  return { year, month, day };
}

export function parseIsoTime(raw: string): { hour: number; minute: number } | null {
  const m = /^(\d{2}):(\d{2})(?::(\d{2}))?$/.exec(raw.trim());
  if (!m) return null;
  const hour = Number(m[1]);
  const minute = Number(m[2]);
  const sec = m[3] !== undefined ? Number(m[3]) : 0;
  if (hour < 0 || hour > 23 || minute < 0 || minute > 59 || sec < 0 || sec > 59) return null;
  return { hour, minute };
}

export function formatIsoDate(year: number, month: number, day: number): string {
  return `${pad4(year)}-${pad2(month)}-${pad2(day)}`;
}

export function formatIsoTime(hour: number, minute: number): string {
  return `${pad2(hour)}:${pad2(minute)}`;
}

export function todayIsoDate(now = new Date()): string {
  return formatIsoDate(now.getFullYear(), now.getMonth() + 1, now.getDate());
}

export function stepMonth(year: number, month: number, delta: number): { year: number; month: number } {
  const total = year * 12 + (month - 1) + delta;
  const nextYear = Math.floor(total / 12);
  const nextMonth = ((total % 12) + 12) % 12 + 1;
  return { year: Math.max(1, Math.min(9999, nextYear)), month: nextMonth };
}

export function parseDateTimeParts(value: string, mode: DateCalendarMode): { date: string; time: string } {
  const trimmed = value.trim();
  if (!trimmed) return { date: "", time: "" };
  if (mode === "time") return { date: "", time: parseIsoTime(trimmed) ? trimmed.slice(0, 5) : "" };
  if (mode === "date") return { date: parseIsoDate(trimmed) ? trimmed : "", time: "" };
  const [d = "", t = ""] = trimmed.split("T");
  return {
    date: parseIsoDate(d) ? d : "",
    time: parseIsoTime(t) ? t.slice(0, 5) : "",
  };
}

export function combineDateTimeParts(date: string, time: string, mode: DateCalendarMode): string {
  if (mode === "date") return date;
  if (mode === "time") return time;
  if (!date && !time) return "";
  if (!date) return "";
  return `${date}T${time || "09:00"}`;
}

export function isValueWithinBounds(value: string, mode: DateCalendarMode, min?: string, max?: string): boolean {
  const minVal = min?.trim();
  const maxVal = max?.trim();
  if (!value) return true;
  if (mode === "date") {
    const cmpMin = minVal ? minVal.slice(0, 10) : undefined;
    const cmpMax = maxVal ? maxVal.slice(0, 10) : undefined;
    if (cmpMin && value < cmpMin) return false;
    if (cmpMax && value > cmpMax) return false;
    return true;
  }
  if (mode === "time") {
    const v = value.slice(0, 5);
    const cmpMin = minVal ? (minVal.includes("T") ? minVal.split("T")[1]?.slice(0, 5) : minVal.slice(0, 5)) : undefined;
    const cmpMax = maxVal ? (maxVal.includes("T") ? maxVal.split("T")[1]?.slice(0, 5) : maxVal.slice(0, 5)) : undefined;
    if (cmpMin && v < cmpMin) return false;
    if (cmpMax && v > cmpMax) return false;
    return true;
  }
  const norm = value.slice(0, 16);
  if (minVal && norm < minVal.slice(0, 16)) return false;
  if (maxVal && norm > maxVal.slice(0, 16)) return false;
  return true;
}

export function validateDateTime(
  raw: string,
  opts: { enableDate?: boolean; enableTime?: boolean; min?: string; max?: string },
): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const mode: DateCalendarMode =
    opts.enableDate === true && opts.enableTime === true ? "datetime" : opts.enableTime === true ? "time" : "date";
  if (mode === "date") {
    if (!parseIsoDate(trimmed)) return "Enter a valid date (YYYY-MM-DD).";
  } else if (mode === "time") {
    if (!parseIsoTime(trimmed)) return "Enter a valid time (HH:MM).";
  } else {
    const idx = trimmed.indexOf("T");
    if (idx < 0 || !parseIsoDate(trimmed.slice(0, idx)) || !parseIsoTime(trimmed.slice(idx + 1))) {
      return "Enter a valid date and time.";
    }
  }
  if (!isValueWithinBounds(trimmed, mode, opts.min, opts.max)) {
    if (opts.min && opts.max) return `Must be between ${opts.min} and ${opts.max}.`;
    if (opts.min) return `Must be on or after ${opts.min}.`;
    if (opts.max) return `Must be on or before ${opts.max}.`;
  }
  return null;
}

export function buildMonthGrid(
  year: number,
  month: number,
  min?: string,
  max?: string,
  today = todayIsoDate(),
): CalendarCell[] {
  const firstDow = new Date(Date.UTC(year, month - 1, 1)).getUTCDay(); // 0=Sun..6=Sat
  const curDays = daysInMonth(year, month);
  const prev = stepMonth(year, month, -1);
  const prevDays = daysInMonth(prev.year, prev.month);
  const next = stepMonth(year, month, 1);

  const minDate = min?.trim() ? min.trim().slice(0, 10) : undefined;
  const maxDate = max?.trim() ? max.trim().slice(0, 10) : undefined;

  const cells: CalendarCell[] = [];
  for (let i = 0; i < 42; i++) {
    let cy = year;
    let cm = month;
    let cd: number;
    let inMonth = true;
    if (i < firstDow) {
      cy = prev.year;
      cm = prev.month;
      cd = prevDays - (firstDow - 1 - i);
      inMonth = false;
    } else if (i >= firstDow + curDays) {
      cy = next.year;
      cm = next.month;
      cd = i - (firstDow + curDays) + 1;
      inMonth = false;
    } else {
      cd = i - firstDow + 1;
    }
    const iso = formatIsoDate(cy, cm, cd);
    const disabled = (minDate !== undefined && iso < minDate) || (maxDate !== undefined && iso > maxDate);
    cells.push({ iso, day: cd, inMonth, disabled, isToday: iso === today });
  }
  return cells;
}

export function monthTitle(year: number, month: number): string {
  const d = new Date(Date.UTC(year, month - 1, 1));
  try {
    return new Intl.DateTimeFormat("en-US", { month: "long", year: "numeric", timeZone: "UTC" }).format(d);
  } catch {
    return `${year}-${pad2(month)}`;
  }
}

export function localTimeZoneShort(): string {
  try {
    const parts = new Intl.DateTimeFormat(undefined, { timeZoneName: "short" }).formatToParts(new Date());
    return parts.find((p) => p.type === "timeZoneName")?.value ?? "";
  } catch {
    return "";
  }
}
