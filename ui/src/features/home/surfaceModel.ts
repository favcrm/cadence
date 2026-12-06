/**
 * Pure model for A2UI Beyond Form (`cadence/chat-v2`, CAD-2970):
 * parses `CHAT_V2_CATALOG` envelopes, computes Breakdown shares & reloads,
 * and filters/sorts DataTable rows. Zero React dependencies.
 */
import { ACTION_MARK, binding, resolve, type Comp, type Data } from "./formModel";
import type { ThreadEntry } from "./thread";

export const CHAT_V2_CATALOG = "https://cadencecloud.app/catalogs/chat/v2.json";

export type SurfaceTone = "ok" | "warn" | "fail" | "info" | "accent" | "muted";

export type KpiItem = {
  label: string;
  value: string;
  delta?: string;
  tone?: SurfaceTone;
};

export type SeriesPoint = {
  label: string;
  value: number;
  secondary?: number;
};

export type MetricWindow = {
  window: string;
  kpis: KpiItem[];
  series?: SeriesPoint[];
};

export type BreakdownItem = {
  label: string;
  amount: number;
};

export type TableColumn = {
  key: string;
  label: string;
  kind: "text" | "number" | "status" | "issue";
  sortable: boolean;
};

export type CompareOption = {
  id: string;
  title: string;
  badge?: string;
  badgeTone?: SurfaceTone;
  recommended?: boolean;
  details: { label: string; value: string }[];
};

export type ChatV2Surface = {
  id: string;
  catalogId: typeof CHAT_V2_CATALOG;
  comps: Map<string, Comp>;
  data: Data;
  order: Comp[];
  hasUniqueComponentIds: boolean;
};

const TONES = new Set<string>(["ok", "warn", "fail", "info", "accent", "muted"]);
const COL_KINDS = new Set<string>(["text", "number", "status", "issue"]);
const MAX_DEPTH = 4;

export function asTone(v: unknown): SurfaceTone | undefined {
  return typeof v === "string" && TONES.has(v) ? (v as SurfaceTone) : undefined;
}

export function isChatV2Entry(entry: ThreadEntry): boolean {
  const create = (entry.payload?.a2ui as { createSurface?: { catalogId?: unknown } } | undefined)?.createSurface;
  return create?.catalogId === CHAT_V2_CATALOG;
}

export function parseChatV2Surface(entry: ThreadEntry): ChatV2Surface | null {
  const create = (entry.payload?.a2ui as { createSurface?: unknown } | undefined)?.createSurface as
    | { surfaceId?: unknown; catalogId?: unknown; components?: unknown; dataModel?: unknown }
    | undefined;
  if (
    !create ||
    create.catalogId !== CHAT_V2_CATALOG ||
    typeof create.surfaceId !== "string" ||
    !Array.isArray(create.components)
  ) {
    return null;
  }
  const comps = new Map<string, Comp>();
  for (const c of create.components) {
    if (!c || typeof c !== "object" || typeof (c as Comp).id !== "string" || typeof (c as Comp).component !== "string") {
      return null;
    }
    comps.set((c as Comp).id, c as Comp);
  }
  if (!comps.has("root")) return null;
  const data = create.dataModel && typeof create.dataModel === "object" && !Array.isArray(create.dataModel)
    ? (create.dataModel as Data)
    : {};

  const order: Comp[] = [];
  const seen = new Set<string>();
  const visit = (id: string, depth: number) => {
    const comp = comps.get(id);
    if (!comp || depth > MAX_DEPTH || seen.has(id)) return;
    seen.add(id);
    order.push(comp);
    const kids = Array.isArray(comp.children) ? comp.children : typeof comp.child === "string" ? [comp.child] : [];
    for (const k of kids) if (typeof k === "string") visit(k, depth + 1);
  };
  visit("root", 1);
  if (order.length === 0) return null;
  return { id: create.surfaceId, catalogId: CHAT_V2_CATALOG, comps, data, order, hasUniqueComponentIds: comps.size === create.components.length };
}

export function readKpis(raw: unknown): KpiItem[] {
  if (!Array.isArray(raw)) return [];
  const out: KpiItem[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    if (typeof obj.label !== "string" || typeof obj.value !== "string") continue;
    out.push({
      label: obj.label,
      value: obj.value,
      delta: typeof obj.delta === "string" ? obj.delta : undefined,
      tone: asTone(obj.tone),
    });
  }
  return out;
}

export function readSeries(raw: unknown): SeriesPoint[] {
  if (!Array.isArray(raw)) return [];
  const out: SeriesPoint[] = [];
  for (const pt of raw) {
    if (!pt || typeof pt !== "object") continue;
    const obj = pt as Record<string, unknown>;
    if (typeof obj.label !== "string" || typeof obj.value !== "number" || !Number.isFinite(obj.value)) continue;
    out.push({
      label: obj.label,
      value: obj.value,
      secondary: typeof obj.secondary === "number" && Number.isFinite(obj.secondary) ? obj.secondary : undefined,
    });
  }
  return out;
}

export function readMetricWindows(raw: unknown, complete = false): MetricWindow[] {
  if (!Array.isArray(raw)) return [];
  const out: MetricWindow[] = [];
  for (const w of raw) {
    if (!w || typeof w !== "object") continue;
    const obj = w as Record<string, unknown>;
    if (typeof obj.window !== "string") continue;
    const kpis = readKpis(obj.kpis);
    if (kpis.length === 0) continue;
    const series = obj.series !== undefined ? readSeries(obj.series) : undefined;
    if (complete) {
      if (!Array.isArray(obj.kpis) || kpis.length !== obj.kpis.length) return [];
      if (obj.series !== undefined && (!Array.isArray(obj.series) || !series?.length || series.length !== obj.series.length)) return [];
    }
    out.push({ window: obj.window, kpis, series });
  }
  return out;
}

export function readBreakdownItems(raw: unknown): BreakdownItem[] {
  if (!Array.isArray(raw)) return [];
  const out: BreakdownItem[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    if (typeof obj.label !== "string") continue;
    const amount = typeof obj.amount === "number" && Number.isFinite(obj.amount) && obj.amount >= 0 ? obj.amount : 0;
    out.push({ label: obj.label, amount });
  }
  return out;
}

/** Largest-remainder method so whole percentages always sum to 100 when total > 0. */
export function wholeShares(amounts: readonly number[]): number[] {
  const shown = amounts.reduce((sum, n) => sum + Math.max(0, n), 0);
  if (shown <= 0) return amounts.map(() => 0);
  const exact = amounts.map((a) => (Math.max(0, a) / shown) * 100);
  const shares = exact.map(Math.floor);
  let left = 100 - shares.reduce((sum, s) => sum + s, 0);
  const byRemainder = exact
    .map((value, index) => ({ index, rest: value - Math.floor(value) }))
    .sort((a, b) => b.rest - a.rest);
  for (const { index, rest } of byRemainder) {
    if (left <= 0 || rest <= 0) break;
    shares[index] = (shares[index] ?? 0) + 1;
    left -= 1;
  }
  return shares;
}

export function formatAmount(value: number, currency?: string, unit?: string): string {
  const code = currency?.trim();
  if (code) {
    try {
      return new Intl.NumberFormat(undefined, {
        style: "currency",
        currency: code,
        currencyDisplay: "narrowSymbol",
        minimumFractionDigits: Number.isInteger(value) ? 0 : 2,
        maximumFractionDigits: 2,
      }).format(value);
    } catch {
      const plain = new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 }).format(value);
      return `${code}${plain}`;
    }
  }
  const plain = new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 }).format(value);
  const suffix = unit?.trim();
  return suffix ? `${plain} ${suffix}` : plain;
}

export function answeredBreakdown(
  surface: ChatV2Surface,
  answer: string,
): { items: BreakdownItem[]; known: boolean } | null {
  const bk = surface.order.find((c) => c.component === "Breakdown");
  if (!bk) return null;
  const path = binding(bk.items);
  if (path === null) return null;
  const at = answer.lastIndexOf(ACTION_MARK);
  if (at < 0) return { items: [], known: false };
  try {
    const parsed = JSON.parse(answer.slice(at + ACTION_MARK.length)) as {
      action?: { context?: Record<string, unknown> };
    };
    const ctx = parsed.action?.context;
    if (!ctx || typeof ctx !== "object") return { items: [], known: false };
    const buttons = surface.order.filter((c) => c.component === "Button");
    for (const btn of buttons) {
      const evCtx = (btn.action as { event?: { context?: Record<string, unknown> } } | undefined)?.event?.context;
      if (!evCtx) continue;
      for (const [k, ref] of Object.entries(evCtx)) {
        if (binding(ref) === path && Object.hasOwn(ctx, k)) {
          const items = readBreakdownItems(ctx[k]);
          return { items, known: items.length > 0 };
        }
      }
    }
    return { items: [], known: false };
  } catch {
    return { items: [], known: false };
  }
}

export function surfaceAnswerKnown(entry: ThreadEntry, answerText: string): boolean {
  const v2 = parseChatV2Surface(entry);
  if (!v2) return false;
  return answeredBreakdown(v2, answerText)?.known === true;
}

export function readTableColumns(raw: unknown): TableColumn[] {
  if (!Array.isArray(raw)) return [];
  const out: TableColumn[] = [];
  for (const col of raw) {
    if (!col || typeof col !== "object") continue;
    const obj = col as Record<string, unknown>;
    if (typeof obj.key !== "string" || typeof obj.label !== "string") continue;
    const kind = typeof obj.kind === "string" && COL_KINDS.has(obj.kind) ? (obj.kind as TableColumn["kind"]) : "text";
    out.push({ key: obj.key, label: obj.label, kind, sortable: obj.sortable === true });
  }
  return out;
}

export function readTableRows(raw: unknown): Record<string, unknown>[] {
  if (!Array.isArray(raw)) return [];
  return raw.filter((r): r is Record<string, unknown> => !!r && typeof r === "object" && !Array.isArray(r));
}

export function filterAndSortRows(
  rows: readonly Record<string, unknown>[],
  filterColumn: string | undefined,
  filterValue: string,
  sortKey: string | null,
  sortAsc: boolean,
): Record<string, unknown>[] {
  const filtered =
    filterColumn && filterValue !== "__all__"
      ? rows.filter((r) => String(r[filterColumn] ?? "") === filterValue)
      : [...rows];
  if (!sortKey) return filtered;
  return filtered.sort((a, b) => {
    const va = a[sortKey];
    const vb = b[sortKey];
    const cmp =
      typeof va === "number" && typeof vb === "number"
        ? va - vb
        : String(va ?? "").localeCompare(String(vb ?? ""), undefined, { numeric: true });
    return sortAsc ? cmp : -cmp;
  });
}

export function readCompareOptions(raw: unknown, complete = false): CompareOption[] {
  if (!Array.isArray(raw)) return [];
  const out: CompareOption[] = [];
  for (const opt of raw) {
    if (!opt || typeof opt !== "object") continue;
    const obj = opt as Record<string, unknown>;
    if (typeof obj.id !== "string" || typeof obj.title !== "string") continue;
    const rawDetails = Array.isArray(obj.details) ? obj.details : [];
    const details: { label: string; value: string }[] = [];
    for (const d of rawDetails) {
      if (!d || typeof d !== "object") continue;
      const doObj = d as Record<string, unknown>;
      if (typeof doObj.label === "string" && typeof doObj.value === "string") {
        details.push({ label: doObj.label, value: doObj.value });
      }
    }
    if (complete && (!details.length || details.length !== rawDetails.length || out.some((option) => option.id === obj.id))) return [];
    out.push({
      id: obj.id,
      title: obj.title,
      badge: typeof obj.badge === "string" ? obj.badge : undefined,
      badgeTone: asTone(obj.badgeTone),
      recommended: obj.recommended === true,
      details,
    });
  }
  return out;
}

export function surfaceTitle(surface: ChatV2Surface): string | null {
  const buttonLabels = new Set(
    surface.order.filter((c) => c.component === "Button" && typeof c.child === "string").map((c) => c.child as string),
  );
  const titleComp = surface.order.find(
    (c) => c.component === "Text" && c.variant !== "caption" && !buttonLabels.has(c.id),
  );
  if (!titleComp) return null;
  const val = resolve(titleComp.text, surface.data);
  return typeof val === "string" && val.trim() ? val.trim() : null;
}

export function surfaceHasSubmit(surface: ChatV2Surface): boolean {
  return surface.order.some((c) => c.component === "Button");
}
