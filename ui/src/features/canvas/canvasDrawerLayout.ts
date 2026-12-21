import type { Surface, TabKind } from "./canvasStoreTypes";

// ---- width (remembered per browser; every storage access is guarded) ----

const WIDTH_KEY = "cadence.canvas.width";
export const MIN_WIDTH = 360;

/** `floor` lifts the minimum (a kind's default floor), and with it the cap
 *  when 60% of a narrow viewport would sit under that floor. */
export function clampWidth(px: number, viewport: number, floor = MIN_WIDTH): number {
  const max = Math.max(floor, Math.floor(viewport * 0.6));
  return Math.min(max, Math.max(floor, Math.round(px)));
}

/** The width when the operator has not dragged one: it scales with the
 *  viewport, wider for kinds that are read as a page. */
export function defaultWidth(kind: TabKind, viewport: number): number {
  const [share, lo, hi] = defaultRange(kind);
  return Math.min(hi, Math.max(lo, Math.round(viewport * share)));
}

function defaultRange(kind: TabKind): [number, number, number] {
  // The sheet scrolls horizontally, so its default can leave room for chat at 1024px.
  if (kind === "workbook") return [0.45, MIN_WIDTH, 960];
  if (kind === "transcript") return [0.48, 480, 820];
  return kind === "app" || kind === "html" || kind === "csv" || kind === "pdf" || kind === "project" || kind === "issue" || kind === "wiki"
    ? [0.55, 560, 960]
    : [0.45, 480, 760];
}

/** The default width, held to its kind's floor even where 60% of the
 *  viewport is smaller (a 900px window keeps a document at 560px). */
export function defaultWidthFor(kind: TabKind, viewport: number): number {
  return clampWidth(defaultWidth(kind, viewport), viewport, defaultRange(kind)[1]);
}

/** The width the operator dragged to, or null (it wins over the default). */
export function readWidth(): number | null {
  try {
    const raw = globalThis.localStorage?.getItem(WIDTH_KEY);
    if (raw === null || raw === undefined) return null;
    const n = Number(raw);
    return Number.isFinite(n) && n >= MIN_WIDTH ? n : null;
  } catch {
    return null;
  }
}

export function writeWidth(px: number): void {
  try {
    globalThis.localStorage?.setItem(WIDTH_KEY, String(px));
  } catch {
    // Blocked storage: the width just is not remembered.
  }
}

/** push | cover | sheet — by viewport and the room the chat keeps. */
export type CanvasMode = "push" | "cover" | "sheet";
export const SHEET_BELOW = 640;
export const CHAT_MIN = 320;
const SIDEBAR = 208;
/** The board's folded sidebar (styles.css), which stays beside a Home canvas that is expanded. */
export const SIDEBAR_RAIL = 64;

export interface DrawerLayout {
  mode: CanvasMode;
  width: number;
  /** App canvases end before the right-docked assistant. Home stays flush right. */
  right?: number;
  /** Expanded beyond the workspace: the canvas covers the chat, which keeps a rail of its own. */
  full?: true;
}

/**
 * App canvases cover the workspace without resizing its frame or the right
 * assistant. Narrow app views use a sheet. Home retains its push/cover rule.
 */
export function drawerLayout(
  viewport: number,
  want: number,
  surface: Surface,
  workspace: { left: number; right: number } | null,
  expanded = false,
): DrawerLayout {
  if (viewport < SHEET_BELOW || (surface === "app" && viewport < 1024)) {
    return { mode: "sheet", width: viewport };
  }
  if (surface === "app" && workspace !== null) {
    const room = workspace.right - workspace.left;
    if (room < MIN_WIDTH) return { mode: "sheet", width: viewport };
    return { mode: "cover", width: expanded ? room : Math.min(want, room), right: Math.max(0, viewport - workspace.right) };
  }
  // Expanded (CAD-2657): the canvas takes the whole window beside the folded
  // sidebar; its own left rail holds the chat.
  if (expanded) return { mode: "cover", width: viewport - (viewport >= 1024 ? SIDEBAR_RAIL : 0), full: true };
  const main = viewport - (viewport >= 1024 ? SIDEBAR : 0);
  const need = surface === "home" ? CHAT_MIN : CHAT_MIN + 320 + 42;
  if (main - want >= need) return { mode: "push", width: want };
  // Without an app workspace, retain the page-based cap.
  const cap = main - CHAT_MIN - 28;
  if (cap < MIN_WIDTH) return { mode: "sheet", width: viewport };
  return { mode: "cover", width: Math.min(want, cap) };
}
