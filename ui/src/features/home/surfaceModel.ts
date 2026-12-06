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

export type ReadOnlySurfaceKind = "metrics" | "table" | "compare";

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

export function readMetricWindows(raw: unknown): MetricWindow[] {
  if (!Array.isArray(raw)) return [];
  const out: MetricWindow[] = [];
  for (const w of raw) {
    if (!w || typeof w !== "object") continue;
    const obj = w as Record<string, unknown>;
    if (typeof obj.window !== "string") continue;
    const kpis = readKpis(obj.kpis);
    if (kpis.length === 0) continue;
    const series = obj.series !== undefined ? readSeries(obj.series) : undefined;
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

export function readCompareOptions(raw: unknown): CompareOption[] {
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

const SNAPSHOT_FIELDS: Readonly<Record<string, readonly string[]>> = {
  Card: ["child"],
  Column: ["children", "align", "justify"],
  Row: ["children", "align", "justify"],
  Text: ["text", "variant"],
  Divider: ["axis"],
  MetricStrip: ["items", "window", "windows"],
  MiniChart: ["data", "seriesLabel", "secondaryLabel"],
  DataTable: ["columns", "rows", "totalCount", "filterColumn", "disclosureKey"],
  OptionCompare: ["options"],
};
const COMPONENT_FIELDS = ["id", "component", "weight"];
const KPI_FIELDS = ["label", "value", "delta", "tone"];
const SERIES_FIELDS = ["label", "value", "secondary"];
const WINDOW_FIELDS = ["window", "kpis", "series"];
const OPTION_FIELDS = ["id", "title", "badge", "badgeTone", "recommended", "details"];
const DETAIL_FIELDS = ["label", "value"];
const COLUMN_FIELDS = ["key", "label", "kind", "sortable"];
const ALIGN = ["start", "center", "end", "stretch"];
const JUSTIFY = [...ALIGN, "spaceBetween", "spaceAround", "spaceEvenly"];

const isString = (value: unknown): value is string => typeof value === "string";
const isBoolean = (value: unknown): boolean => typeof value === "boolean";
const isId = (value: unknown): value is string => isString(value) && /^[A-Za-z0-9_-]{1,64}$/.test(value);
const isNumber = (value: unknown): boolean => typeof value === "number" && Number.isFinite(value);
const isTone = (value: unknown): boolean => asTone(value) !== undefined;
const optional = (value: unknown, valid: (value: unknown) => boolean): boolean => value === undefined || valid(value);

function hasOnlyFields(record: Data, keys: readonly string[], shared?: readonly string[]): boolean {
  for (const key in record) {
    if (Object.hasOwn(record, key) && !keys.includes(key) && !shared?.includes(key)) return false;
  }
  return true;
}

function records(value: unknown, max: number, keys: readonly string[] | null, valid: (record: Data) => boolean, min = 1): boolean {
  return Array.isArray(value) && value.length >= min && value.length <= max && value.every((item: unknown) => {
    if (item === null || typeof item !== "object" || Array.isArray(item)) return false;
    const record = item as Data;
    return (!keys || hasOnlyFields(record, keys)) && valid(record);
  });
}

function validKpis(value: unknown): boolean {
  return records(value, 8, KPI_FIELDS, (kpi) => isString(kpi.label) && isString(kpi.value) &&
    optional(kpi.delta, isString) && optional(kpi.tone, isTone));
}

function validSeries(value: unknown): boolean {
  return records(value, 24, SERIES_FIELDS, (point) => isString(point.label) && isNumber(point.value) && optional(point.secondary, isNumber));
}

function validWindows(value: unknown): boolean {
  const hasSelector = Array.isArray(value) && value.length > 1;
  const seen = new Set<string>();
  return records(value, 4, WINDOW_FIELDS, (window) => {
    if (!isString(window.window) || (hasSelector && !window.window) || seen.has(window.window)) return false;
    seen.add(window.window);
    return validKpis(window.kpis) && optional(window.series, validSeries);
  });
}

function validOptions(value: unknown): boolean {
  const ids = new Set<string>();
  return records(value, 4, OPTION_FIELDS, (option) => {
    if (!isId(option.id) || ids.has(option.id)) return false;
    ids.add(option.id);
    return isString(option.title) && optional(option.badge, isString) && optional(option.badgeTone, isTone) &&
      optional(option.recommended, isBoolean) &&
      records(option.details, 6, DETAIL_FIELDS, (detail) => isString(detail.label) && isString(detail.value));
  }, 2);
}

function validTable(comp: Comp, data: Data): boolean {
  const columns = new Map<string, string>();
  if (!records(comp.columns, 6, COLUMN_FIELDS, (column) => {
    if (!isId(column.key) || columns.has(column.key) || !isString(column.label) || !optional(column.sortable, isBoolean)) return false;
    const kind = column.kind === undefined ? "text" : column.kind;
    if (!isString(kind) || !COL_KINDS.has(kind)) return false;
    columns.set(column.key, kind);
    return true;
  })) return false;
  const filter = comp.filterColumn;
  const disclosure = comp.disclosureKey;
  if (filter !== undefined && (!isString(filter) || !columns.has(filter))) return false;
  if (disclosure !== undefined && !isId(disclosure)) return false;
  if (comp.totalCount !== undefined && (typeof comp.totalCount !== "number" ||
    !Number.isInteger(comp.totalCount) || comp.totalCount < 0)) return false;

  return records(resolve(comp.rows, data), 20, null, (row) => {
    for (const [key, kind] of columns) {
      if (!Object.hasOwn(row, key)) return false;
      const value = row[key];
      if (!isString(value) && !isNumber(value)) return false;
      if (kind === "issue" && !isId(value)) return false;
      if (key === filter && !isString(value)) return false;
    }
    // Declared cells win over disclosure and tone metadata, as in chat-v2.
    for (const key in row) {
      if (!Object.hasOwn(row, key) || columns.has(key)) continue;
      if (key.endsWith("_tone")) {
        if (columns.get(key.slice(0, -5)) !== "status" || !isTone(row[key])) return false;
      } else if (key !== disclosure || !isString(row[key])) return false;
    }
    return true;
  }, 0);
}

/** Validate the values the shared renderer uses before promoting a persisted chat-v2 card.
 * The inline readers remain tolerant; agent_surface.rs owns the full wire contract. */
export function isCompleteSnapshot(surface: ChatV2Surface, kind: ReadOnlySurfaceKind): boolean {
  if (!isId(surface.id) || !surface.hasUniqueComponentIds || surface.order.length !== surface.comps.size) return false;
  const { comps, data } = surface;
  let primary = false;
  let chart = false;
  let edges = 0;
  for (const c of surface.order) {
    if (!isId(c.id) || !Object.hasOwn(SNAPSHOT_FIELDS, c.component) ||
      !hasOnlyFields(c, SNAPSHOT_FIELDS[c.component], COMPONENT_FIELDS) || !optional(c.weight, isNumber)) return false;
    if (c.component === "Card") {
      if (!isString(c.child) || !comps.has(c.child)) return false;
      edges++;
      continue;
    }
    if (c.component === "Column" || c.component === "Row") {
      if (!Array.isArray(c.children) || !c.children.length ||
        !c.children.every((id: unknown) => isString(id) && comps.has(id)) ||
        !optional(c.align, (value) => isString(value) && ALIGN.includes(value)) ||
        !optional(c.justify, (value) => isString(value) && JUSTIFY.includes(value))) return false;
      edges += c.children.length;
      continue;
    }
    switch (c.component) {
      case "Text":
        if (!isString(resolve(c.text, data)) || (c.variant !== undefined && c.variant !== "body" && c.variant !== "caption")) return false;
        break;
      case "Divider":
        if (c.axis !== undefined && c.axis !== "horizontal") return false;
        break;
      case "MetricStrip":
        if (kind !== "metrics" || primary || !validKpis(resolve(c.items, data)) || !optional(c.window, isString) ||
          (c.windows !== undefined && !validWindows(resolve(c.windows, data)))) return false;
        primary = true;
        break;
      case "MiniChart":
        if (kind !== "metrics" || chart || !validSeries(resolve(c.data, data)) ||
          !optional(c.seriesLabel, isString) || !optional(c.secondaryLabel, isString)) return false;
        chart = true;
        break;
      case "DataTable":
        if (kind !== "table" || primary || !validTable(c, data)) return false;
        primary = true;
        break;
      case "OptionCompare":
        if (kind !== "compare" || primary || !validOptions(resolve(c.options, data))) return false;
        primary = true;
        break;
      default:
        return false;
    }
  }
  return (primary || chart) && edges === surface.order.length - 1;
}

export function surfaceTitleComponent(surface: ChatV2Surface): Comp | undefined {
  const buttonLabels = new Set(
    surface.order.filter((c) => c.component === "Button" && typeof c.child === "string").map((c) => c.child as string),
  );
  return surface.order.find(
    (c) => c.component === "Text" && c.variant !== "caption" && !buttonLabels.has(c.id),
  );
}

export function surfaceTitle(surface: ChatV2Surface): string | null {
  const titleComp = surfaceTitleComponent(surface);
  if (!titleComp) return null;
  const val = resolve(titleComp.text, surface.data);
  return typeof val === "string" && val.trim() ? val.trim() : null;
}

export function surfaceHasSubmit(surface: ChatV2Surface): boolean {
  return surface.order.some((c) => c.component === "Button");
}
