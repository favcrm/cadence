import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import { useLocaleTag, useTranslate } from "../lib/locale";
import { clockInZone } from "../lib/timeZone";
import {
  buildMonthGrid,
  combineDateTimeParts,
  formatIsoDate,
  formatIsoTime,
  monthTitle,
  parseDateTimeParts,
  parseIsoDate,
  parseIsoTime,
  stepMonth,
  todayIsoDate,
  type DateCalendarMode,
} from "./dateCalendarModel";
import { flipPlacement } from "./selectLogic";

export type DateCalendarInputProps = {
  id?: string;
  mode: DateCalendarMode;
  value: string;
  onChange: (value: string) => void;
  /** Interpret Today and Tomorrow in the schedule's zone, not the device's. */
  timeZone?: string;
  disablePast?: boolean;
  required?: boolean;
  min?: string;
  max?: string;
  disabled?: boolean;
  placeholder?: string;
  "aria-label"?: string;
  "aria-invalid"?: boolean;
  "aria-describedby"?: string;
};

const WEEKDAYS = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"] as const;
const HOURS = Array.from({ length: 24 }, (_, i) => i);
const MINUTES = Array.from({ length: 12 }, (_, i) => i * 5);

// Step calendar days, not elapsed hours in the browser's time zone.
function shiftDay(iso: string, days: number) {
  const day = new Date(`${iso}T00:00:00Z`);
  day.setUTCDate(day.getUTCDate() + days);
  return formatIsoDate(day.getUTCFullYear(), day.getUTCMonth() + 1, day.getUTCDate());
}

/**
 * Custom theme-aware calendar and time picker (CAD-2970).
 * Never renders a native `<input type="date|time|datetime-local">` so browser/OS
 * system popovers and native HTML5 validation bubbles cannot appear.
 */
export function DateCalendarInput({
  id,
  mode,
  value,
  onChange,
  required = false,
  timeZone,
  disablePast = false,
  min: lowerBound,
  max,
  disabled = false,
  placeholder,
  ...rest
}: DateCalendarInputProps) {
  const t = useTranslate();
  const locale = useLocaleTag();
  const reactId = useId();
  const baseId = id ?? reactId;
  const popId = `${baseId}-calendar`;
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const restoreFocus = useRef(false);

  const parts = useMemo(() => parseDateTimeParts(value, mode), [value, mode]);
  const [today, setToday] = useState(todayIsoDate);
  const readToday = () => (timeZone && clockInZone(Date.now() / 1000, timeZone)?.day) || todayIsoDate();
  const minimum = (day: string) => disablePast && (!lowerBound || day > lowerBound) ? day : lowerBound;
  const min = minimum(today);
  const [cursor, setCursor] = useState(parts.date || today);
  const [viewMonth, setViewMonth] = useState<{ year: number; month: number }>(() => parseIsoDate(cursor)!);
  const focusDay = useRef(false);
  const toggle = () => {
    if (open) { close(false); return; }
    const day = readToday();
    const earliest = minimum(day)?.slice(0, 10);
    let initial = parts.date || day;
    if (earliest && initial < earliest) initial = earliest;
    if (max && initial > max.slice(0, 10)) initial = max.slice(0, 10);
    setToday(day);
    setCursor(initial);
    setViewMonth(parseIsoDate(initial) ?? parseIsoDate(day)!);
    focusDay.current = mode !== "time";
    setOpen(true);
  };

  useLayoutEffect(() => {
    if (open || !restoreFocus.current) return;
    restoreFocus.current = false;
    triggerRef.current?.focus();
  }, [open]);

  const close = (restore: boolean) => {
    restoreFocus.current = restore;
    setOpen(false);
  };

  useEffect(() => {
    if (!open) return;
    const onPointer = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (triggerRef.current?.contains(target) || popRef.current?.contains(target)) return;
      close(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        close(true);
      }
    };
    document.addEventListener("pointerdown", onPointer);
    window.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onPointer);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [open]);

  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const trigger = triggerRef.current;
      const pop = popRef.current;
      if (!trigger || !pop) return;
      const rect = trigger.getBoundingClientRect();
      const gap = 4;
      const width = Math.min(Math.max(rect.width, mode === "time" ? 236 : 304), window.innerWidth - 16);
      pop.style.width = `${width}px`;
      const height = pop.offsetHeight;
      const placement = flipPlacement(rect, height, window.innerHeight, gap);
      const top = placement === "below" ? rect.bottom + gap : rect.top - gap - height;
      pop.style.top = `${Math.max(8, Math.min(top, window.innerHeight - height - 8))}px`;
      pop.style.left = `${Math.max(8, Math.min(rect.left, window.innerWidth - width - 8))}px`;
      pop.dataset.placement = placement;
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open, mode, viewMonth.year, viewMonth.month]);

  const cells = useMemo(
    () => (!open || mode === "time" ? [] : buildMonthGrid(viewMonth.year, viewMonth.month, min, max, today)),
    [open, mode, viewMonth.year, viewMonth.month, min, max, today],
  );
  const activeDay = cells.find((cell) => cell.iso === cursor && cell.inMonth && !cell.disabled)
    ?? cells.find((cell) => cell.inMonth && !cell.disabled);
  useLayoutEffect(() => {
    if (!open || !focusDay.current) return;
    focusDay.current = false;
    popRef.current?.querySelector<HTMLButtonElement>(".datecal-day[tabindex='0']")?.focus();
  }, [open, activeDay]);

  const timeParsed = parseIsoTime(parts.time) ?? { hour: 9, minute: 0 };

  const pickDate = (selection: string) => {
    // A reminder can be left open across midnight in its own time zone.
    const day = readToday();
    const iso = selection === "today" ? day : selection === "tomorrow" ? shiftDay(day, 1) : selection;
    const earliest = minimum(day)?.slice(0, 10);
    setToday(day);
    if (earliest && iso < earliest) {
      setCursor(earliest);
      setViewMonth(parseIsoDate(earliest) ?? viewMonth);
      focusDay.current = true;
      return;
    }
    if (maxDateBound && iso > maxDateBound) return;
    onChange(combineDateTimeParts(iso, parts.time || "09:00", mode));
    if (mode === "date") {
      close(true);
    } else {
      setCursor(iso);
      setViewMonth(parseIsoDate(iso)!);
    }
  };

  const pickTime = (hour: number, minute: number) => {
    const timeStr = formatIsoTime(hour, minute);
    const dateStr = parts.date || today;
    onChange(combineDateTimeParts(dateStr, timeStr, mode));
  };

  const onGridKey = (event: ReactKeyboardEvent<HTMLButtonElement>, index: number) => {
    const step =
      event.key === "ArrowRight"
        ? 1
        : event.key === "ArrowLeft"
          ? -1
          : event.key === "ArrowDown"
            ? 7
            : event.key === "ArrowUp"
              ? -7
              : 0;
    if (step === 0) return;
    event.preventDefault();
    const next = shiftDay(cells[index]!.iso, step);
    const date = parseIsoDate(next);
    if (!date || (minDateBound && next < minDateBound) || (maxDateBound && next > maxDateBound)) return;
    focusDay.current = true;
    setCursor(next);
    setViewMonth(date);
  };

  const displayText =
    mode === "date" && parts.date
      ? new Date(`${parts.date}T00:00:00Z`).toLocaleDateString(locale === "en" ? "en-GB" : locale, {
          day: "numeric", month: "short", year: "numeric", timeZone: "UTC",
        })
      : mode === "datetime" && parts.date && parts.time
      ? `${parts.date} · ${parts.time}`
      : value || placeholder || (mode === "time" ? t("Select time") : mode === "datetime" ? t("Select date & time") : t("Select date"));

  const hasValue = Boolean(value.trim());
  const minDateBound = min?.trim() ? min.trim().slice(0, 10) : undefined;
  const maxDateBound = max?.trim() ? max.trim().slice(0, 10) : undefined;
  const todayAllowed = (!minDateBound || today >= minDateBound) && (!maxDateBound || today <= maxDateBound);
  const tomorrow = open && mode === "date" ? shiftDay(today, 1) : "";
  const title = open && mode !== "time" ? monthTitle(viewMonth.year, viewMonth.month) : "";
  const monthKey = formatIsoDate(viewMonth.year, viewMonth.month, 1).slice(0, 7);
  const navigateMonth = (delta: -1 | 1) => {
    const next = stepMonth(viewMonth.year, viewMonth.month, delta);
    const bound = delta < 0 ? minDateBound : maxDateBound;
    // Don't leave focus on a navigation button that is about to become disabled.
    focusDay.current = bound?.slice(0, 7) === formatIsoDate(next.year, next.month, 1).slice(0, 7);
    setViewMonth(next);
  };

  return (
    <>
      <button
        ref={triggerRef}
        id={baseId}
        type="button"
        disabled={disabled}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? popId : undefined}
        aria-label={rest["aria-label"]}
        aria-invalid={rest["aria-invalid"]}
        aria-describedby={rest["aria-describedby"] ?? (hasValue ? `${baseId}-value` : undefined)}
        className="field num datecal-trigger"
        data-placeholder={!hasValue || undefined}
        onClick={toggle}
      >
        <span id={`${baseId}-value`} className="datecal-value">{displayText}</span>
        {mode === "time" ? (
          <svg className="datecal-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" aria-hidden="true">
            <circle cx="8" cy="8" r="5.5" />
            <path d="M8 5v3.2l2.1 1.2" />
          </svg>
        ) : (
          <svg className="datecal-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <rect x="2.25" y="3.25" width="11.5" height="10.5" rx="1.75" />
            <path d="M2.25 6.5h11.5M5.5 2v2.2M10.5 2v2.2" />
          </svg>
        )}
      </button>

      {open &&
        createPortal(
          <div
            ref={popRef}
            id={popId}
            role="dialog"
            aria-label={mode === "time" ? t("Choose time") : t("Choose date")}
            className="datecal-pop"
            onKeyDown={(event) => {
              if (event.key !== "Tab") return;
              const stops = event.currentTarget.querySelectorAll("button:enabled:not([tabindex='-1'])");
              if (event.target === stops[event.shiftKey ? 0 : stops.length - 1]) {
                event.preventDefault();
                close(true);
              }
            }}
          >
            {mode !== "time" && (
              <>
                <div className="datecal-head">
                  <button
                    type="button"
                    className="datecal-nav"
                    aria-label={t("Previous month")}
                    disabled={!!minDateBound && minDateBound.slice(0, 7) >= monthKey}
                    onClick={() => navigateMonth(-1)}
                  >
                    ‹
                  </button>
                  <span className="datecal-title" aria-live="polite">{title}</span>
                  <button
                    type="button"
                    className="datecal-nav"
                    aria-label={t("Next month")}
                    disabled={!!maxDateBound && maxDateBound.slice(0, 7) <= monthKey}
                    onClick={() => navigateMonth(1)}
                  >
                    ›
                  </button>
                </div>

                <div className="datecal-weekdays" aria-hidden="true">
                  {WEEKDAYS.map((day) => (
                    <span key={day}>{day}</span>
                  ))}
                </div>

                <div className="datecal-grid" role="group" aria-label={title}>
                  {cells.map((cell, index) => {
                    const selected = parts.date === cell.iso;
                    return (
                      <button
                        key={cell.iso}
                        type="button"
                        data-cal-idx={index}
                        data-date={cell.iso}
                        data-outside={!cell.inMonth || undefined}
                        data-today={cell.isToday || undefined}
                        aria-label={cell.iso}
                        aria-current={cell.isToday ? "date" : undefined}
                        aria-pressed={selected}
                        tabIndex={cell === activeDay ? 0 : -1}
                        disabled={cell.disabled}
                        className="datecal-day num"
                        onClick={() => pickDate(cell.iso)}
                        onKeyDown={(event) => onGridKey(event, index)}
                      >
                        {cell.day}
                      </button>
                    );
                  })}
                </div>
              </>
            )}

            {mode !== "date" && (
              <div className="datecal-time" aria-label={t("Time")}>
                <div className="datecal-time-col">
                  <span className="datecal-time-lbl">{t("Hour")}</span>
                  <div className="datecal-time-list">
                    {HOURS.map((h) => (
                      <button
                        key={h}
                        type="button"
                        className="datecal-time-btn num"
                        aria-pressed={timeParsed.hour === h}
                        onClick={() => pickTime(h, timeParsed.minute)}
                      >
                        {String(h).padStart(2, "0")}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="datecal-time-col">
                  <span className="datecal-time-lbl">{t("Min")}</span>
                  <div className="datecal-time-list">
                    {MINUTES.map((m) => (
                      <button
                        key={m}
                        type="button"
                        className="datecal-time-btn num"
                        aria-pressed={timeParsed.minute === m}
                        onClick={() => pickTime(timeParsed.hour, m)}
                      >
                        {String(m).padStart(2, "0")}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            )}

            <div className="datecal-foot">
              {mode !== "time" && (
                <button
                  type="button"
                  className="lnk text-micro"
                  disabled={!todayAllowed}
                  onClick={() => pickDate("today")}
                >
                  {t("Today")}
                </button>
              )}
              {tomorrow && (
                <button type="button" className="lnk text-micro"
                  disabled={!!((minDateBound && tomorrow < minDateBound) || (maxDateBound && tomorrow > maxDateBound))}
                  onClick={() => pickDate("tomorrow")}>
                  {t("Tomorrow")}
                </button>
              )}
              {!required && <button
                type="button"
                className="lnk text-micro datecal-clear"
                disabled={!hasValue}
                onClick={() => {
                  onChange("");
                  close(true);
                }}
              >
                {t("Clear")}
              </button>}
              {mode === "datetime" && (
                <button type="button" className="btn btn-sm btn-primary datecal-done" onClick={() => close(true)}>
                  {t("Done")}
                </button>
              )}
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
