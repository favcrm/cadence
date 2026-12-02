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
import { useTranslate } from "../lib/localeText";
import {
  buildMonthGrid,
  combineDateTimeParts,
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
  min,
  max,
  disabled = false,
  placeholder,
  ...rest
}: DateCalendarInputProps) {
  const t = useTranslate();
  const reactId = useId();
  const baseId = id ?? reactId;
  const popId = `${baseId}-calendar`;
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const restoreFocus = useRef(false);

  const parts = useMemo(() => parseDateTimeParts(value, mode), [value, mode]);
  const today = todayIsoDate();
  const initialDate = parseIsoDate(parts.date) ?? parseIsoDate(today) ?? { year: 2026, month: 1, day: 1 };
  const [viewMonth, setViewMonth] = useState<{ year: number; month: number }>({
    year: initialDate.year,
    month: initialDate.month,
  });

  useEffect(() => {
    if (!open) return;
    const parsed = parseIsoDate(parts.date) ?? parseIsoDate(today);
    if (parsed) setViewMonth({ year: parsed.year, month: parsed.month });
  }, [open, parts.date, today]);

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
      const width = Math.min(Math.max(rect.width, mode === "time" ? 236 : 272), window.innerWidth - 16);
      const placement = flipPlacement(rect, pop.offsetHeight, window.innerHeight, gap);
      let left = rect.left;
      const maxLeft = window.innerWidth - width - 8;
      if (left > maxLeft) left = Math.max(8, maxLeft);
      const top = placement === "below" ? rect.bottom + gap : Math.max(8, rect.top - gap - pop.offsetHeight);
      pop.style.top = `${top}px`;
      pop.style.left = `${left}px`;
      pop.style.width = `${width}px`;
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
    () => (mode === "time" ? [] : buildMonthGrid(viewMonth.year, viewMonth.month, min, max, today)),
    [mode, viewMonth.year, viewMonth.month, min, max, today],
  );

  const timeParsed = parseIsoTime(parts.time) ?? { hour: 9, minute: 0 };

  const pickDate = (iso: string) => {
    const next = combineDateTimeParts(iso, parts.time || "09:00", mode);
    onChange(next);
    if (mode === "date") close(true);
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
    const target = index + step;
    if (target < 0) {
      setViewMonth((m) => stepMonth(m.year, m.month, -1));
      return;
    }
    if (target >= cells.length) {
      setViewMonth((m) => stepMonth(m.year, m.month, 1));
      return;
    }
    const btn = popRef.current?.querySelector<HTMLButtonElement>(`[data-cal-idx="${target}"]`);
    btn?.focus();
  };

  const displayText =
    mode === "datetime" && parts.date && parts.time
      ? `${parts.date} · ${parts.time}`
      : value || placeholder || (mode === "time" ? t("Select time") : mode === "datetime" ? t("Select date & time") : t("Select date"));

  const hasValue = Boolean(value.trim());
  const minDateBound = min?.trim() ? min.trim().slice(0, 10) : undefined;
  const maxDateBound = max?.trim() ? max.trim().slice(0, 10) : undefined;
  const todayAllowed = (!minDateBound || today >= minDateBound) && (!maxDateBound || today <= maxDateBound);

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
        aria-describedby={rest["aria-describedby"]}
        className="field num datecal-trigger"
        data-placeholder={!hasValue || undefined}
        onClick={() => !disabled && setOpen((was) => !was)}
      >
        <span className="datecal-value">{displayText}</span>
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
          >
            {mode !== "time" && (
              <>
                <div className="datecal-head">
                  <button
                    type="button"
                    className="datecal-nav"
                    aria-label={t("Previous month")}
                    onClick={() => setViewMonth((m) => stepMonth(m.year, m.month, -1))}
                  >
                    ‹
                  </button>
                  <span className="datecal-title">{monthTitle(viewMonth.year, viewMonth.month)}</span>
                  <button
                    type="button"
                    className="datecal-nav"
                    aria-label={t("Next month")}
                    onClick={() => setViewMonth((m) => stepMonth(m.year, m.month, 1))}
                  >
                    ›
                  </button>
                </div>

                <div className="datecal-weekdays" aria-hidden="true">
                  {WEEKDAYS.map((day) => (
                    <span key={day}>{day}</span>
                  ))}
                </div>

                <div className="datecal-grid" role="grid" aria-label={monthTitle(viewMonth.year, viewMonth.month)}>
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
                        aria-selected={selected}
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
                  onClick={() => {
                    const parsed = parseIsoDate(today);
                    if (parsed) setViewMonth({ year: parsed.year, month: parsed.month });
                    pickDate(today);
                  }}
                >
                  {t("Today")}
                </button>
              )}
              <button
                type="button"
                className="lnk text-micro datecal-clear"
                disabled={!hasValue}
                onClick={() => {
                  onChange("");
                  close(true);
                }}
              >
                {t("Clear")}
              </button>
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
