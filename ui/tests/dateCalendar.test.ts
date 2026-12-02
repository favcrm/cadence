import {
  buildMonthGrid,
  daysInMonth,
  parseIsoDate,
  parseIsoTime,
  stepMonth,
  validateDateTime,
} from "../src/ui/dateCalendarModel";

function eq(a: unknown, b: unknown, label: string) {
  const x = JSON.stringify(a);
  const y = JSON.stringify(b);
  if (x !== y) throw new Error(`${label}: got ${x}, want ${y}`);
}

// Leap years and month lengths.
eq(daysInMonth(2024, 2), 29, "2024 leap year Feb");
eq(daysInMonth(2025, 2), 28, "2025 non-leap Feb");
eq(daysInMonth(1900, 2), 28, "1900 century non-leap Feb");
eq(daysInMonth(2000, 2), 29, "2000 400-year leap Feb");
eq(daysInMonth(2026, 4), 30, "April 30 days");
eq(daysInMonth(2026, 13), 0, "invalid month");

// Parsing & stepping months.
eq(parseIsoDate("2026-02-29"), null, "non-leap Feb 29 invalid");
eq(parseIsoDate("2024-02-29"), { year: 2024, month: 2, day: 29 }, "leap Feb 29 valid");
eq(parseIsoTime("23:59"), { hour: 23, minute: 59 }, "23:59 valid");
eq(parseIsoTime("24:00"), null, "24:00 invalid");
eq(stepMonth(2026, 1, -1), { year: 2025, month: 12 }, "step backwards over Jan");
eq(stepMonth(2026, 12, 1), { year: 2027, month: 1 }, "step forwards over Dec");

// 42-cell month grid, leading/trailing month markers, today highlight, min/max disabling.
const grid = buildMonthGrid(2026, 12, "2026-12-05", "2026-12-20", "2026-12-10");
eq(grid.length, 42, "calendar grid always renders 6x7 = 42 cells");
const inMonthCells = grid.filter((c) => c.inMonth);
eq(inMonthCells.length, 31, "Dec 2026 has 31 in-month cells");
eq(grid.find((c) => c.iso === "2026-12-10")?.isToday, true, "today marker matches");
eq(grid.find((c) => c.iso === "2026-12-04")?.disabled, true, "before min disabled");
eq(grid.find((c) => c.iso === "2026-12-05")?.disabled, false, "min date enabled");
eq(grid.find((c) => c.iso === "2026-12-20")?.disabled, false, "max date enabled");
eq(grid.find((c) => c.iso === "2026-12-21")?.disabled, true, "after max disabled");

// Custom non-HTML5 validation (date, time, datetime + bounds).
eq(validateDateTime("", { enableDate: true }), null, "blank optional date passes type check");
eq(validateDateTime("2026-02-30", { enableDate: true }), "Enter a valid date (YYYY-MM-DD).", "bad date rejected");
eq(validateDateTime("2026-12-10", { enableDate: true, min: "2026-12-12" }), "Must be on or after 2026-12-12.", "below min date");
eq(validateDateTime("2026-12-25", { enableDate: true, max: "2026-12-20" }), "Must be on or before 2026-12-20.", "above max date");
eq(
  validateDateTime("2026-12-02", { enableDate: true, min: "2026-12-05", max: "2026-12-20" }),
  "Must be between 2026-12-05 and 2026-12-20.",
  "outside range reports both bounds",
);
eq(validateDateTime("14:30", { enableTime: true }), null, "valid time passes");
eq(validateDateTime("29:10", { enableTime: true }), "Enter a valid time (HH:MM).", "bad time rejected");
eq(
  validateDateTime("2026-12-10 09:00", { enableDate: true, enableTime: true }),
  "Enter a valid date and time.",
  "datetime requires ISO T separator",
);
eq(
  validateDateTime("2026-12-10T09:00", {
    enableDate: true,
    enableTime: true,
    min: "2026-12-10T08:00",
    max: "2026-12-10T17:00",
  }),
  null,
  "datetime within bounds passes",
);
