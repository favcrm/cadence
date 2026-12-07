import type { StagedChange, StagedWrite } from "./stagedWrite";

/**
 * Bidi controls, zero-width and other invisible or control characters, shown
 * as `[U+202E]` so a staged value cannot read differently from what it is.
 * Newlines and tabs stay; display only, never applied to what runs.
 */
const HIDDEN =
  /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F\u00AD\u061C\u115F\u1160\u17B4\u17B5\u180B-\u180F\u200B-\u200F\u2028-\u202E\u2060-\u206F\u2800\u3164\uFEFF\uFFA0\uFFF9-\uFFFB\u{1D173}-\u{1D17A}\u{E0000}-\u{E0FFF}]|\u034F|[\uFE00-\uFE0F]/gu;

export const visible = (text: string): string =>
  text.replace(HIDDEN, (c) => `[U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}]`);

export type ReviewTone = "ok" | "warn" | "fail" | "muted";
export type ReviewFieldKind = "text" | "code" | "badge" | "money" | "number" | "date";

export interface ReviewField {
  key: string;
  label: string;
  value: string | null;
  kind?: ReviewFieldKind;
  tone?: ReviewTone;
  before?: string | null;
}

export interface ReviewColumn {
  key: string;
  label: string;
  kind: ReviewFieldKind;
  isNum?: boolean;
}

export interface ReviewCell {
  display: string | null;
  tone?: ReviewTone;
  isNum?: boolean;
  kind?: ReviewFieldKind;
}

export type ReviewBlock =
  | {
      kind: "summary";
      counts: { label: string; count: number }[];
      badges: { label: string; tone: ReviewTone }[];
    }
  | {
      kind: "record_card";
      heading: string;
      title: string;
      id: string | null;
      fields: ReviewField[];
      hiddenFields: ReviewField[];
    }
  | {
      kind: "record_table";
      tableKey: string;
      heading: string;
      rowCount: number;
      omittedCount: number;
      shared: ReviewField[];
      columns: ReviewColumn[];
      allColumns: ReviewColumn[];
      hiddenColumnCount: number;
      rows: { cells: Record<string, ReviewCell>; allFields: ReviewField[] }[];
      footer: { label: string; value: string; tone?: ReviewTone } | null;
    }
  | {
      kind: "text";
      label: string;
      value: string | null;
      before?: string | null;
      diff: boolean;
    };

const MAX_BLOCKS = 24;
const MAX_SUMMARY_ITEMS = 20;
const MAX_TABLE_ROWS = 50;
const MAX_COLS = 16;
const MAX_DEFAULT_COLS = 4;
const MAX_FIELDS = 40;
const MAX_TEXT_LEN = 4000;

const TONES = new Set<ReviewTone>(["ok", "warn", "fail", "muted"]);
const FIELD_KINDS = new Set<ReviewFieldKind>(["text", "code", "badge", "money", "number", "date"]);

const isObj = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

function cleanStr(v: unknown, max = MAX_TEXT_LEN): string | null {
  if (typeof v !== "string") return null;
  const s = visible(v);
  return s.length > max ? `${s.slice(0, max)}…` : s;
}

function cleanOptTone(v: unknown): ReviewTone | undefined {
  return typeof v === "string" && TONES.has(v as ReviewTone) ? (v as ReviewTone) : undefined;
}

function cleanFieldKind(v: unknown): ReviewFieldKind {
  return typeof v === "string" && FIELD_KINDS.has(v as ReviewFieldKind) ? (v as ReviewFieldKind) : "text";
}

function parseReviewField(v: unknown): ReviewField | null {
  if (!isObj(v)) return null;
  const key = cleanStr(v.key, 80);
  const label = cleanStr(v.label, 80);
  if (key === null || label === null) return null;
  const value = v.value === null ? null : cleanStr(v.value);
  if (v.value !== null && value === null) return null;
  const out: ReviewField = { key, label, value };
  if (v.kind !== undefined) out.kind = cleanFieldKind(v.kind);
  const tone = cleanOptTone(v.tone);
  if (tone !== undefined) out.tone = tone;
  if (v.before !== undefined) {
    if (v.before !== null && typeof v.before !== "string") return null;
    out.before = v.before === null ? null : cleanStr(v.before);
  }
  return out;
}

function parseReviewColumn(v: unknown): ReviewColumn | null {
  if (!isObj(v)) return null;
  const key = cleanStr(v.key, 80);
  const label = cleanStr(v.label, 80);
  if (key === null || label === null) return null;
  const kind = cleanFieldKind(v.kind);
  return { key, label, kind, ...(v.isNum === true ? { isNum: true } : {}) };
}

/** Fail-closed parser for server-supplied `row.review_blocks`. Returns undefined if absent or malformed. */
export function parseReviewBlocks(raw: unknown): ReviewBlock[] | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > MAX_BLOCKS) return undefined;
  const out: ReviewBlock[] = [];
  for (const item of raw) {
    if (!isObj(item) || typeof item.kind !== "string") return undefined;
    if (item.kind === "summary") {
      if (!Array.isArray(item.counts) || !Array.isArray(item.badges)) return undefined;
      if (item.counts.length > MAX_SUMMARY_ITEMS || item.badges.length > MAX_SUMMARY_ITEMS) return undefined;
      const counts: { label: string; count: number }[] = [];
      for (const c of item.counts) {
        if (!isObj(c) || typeof c.count !== "number" || !Number.isFinite(c.count) || c.count < 0) return undefined;
        const label = cleanStr(c.label, 80);
        if (label === null) return undefined;
        counts.push({ label, count: Math.floor(c.count) });
      }
      const badges: { label: string; tone: ReviewTone }[] = [];
      for (const b of item.badges) {
        if (!isObj(b)) return undefined;
        const label = cleanStr(b.label, 120);
        const tone = cleanOptTone(b.tone);
        if (label === null || tone === undefined) return undefined;
        badges.push({ label, tone });
      }
      out.push({ kind: "summary", counts, badges });
      continue;
    }
    if (item.kind === "record_card") {
      const heading = cleanStr(item.heading, 80);
      const title = cleanStr(item.title, 200);
      const id = item.id === null || item.id === undefined ? null : cleanStr(item.id, 120);
      if (heading === null || title === null) return undefined;
      if (item.id !== null && item.id !== undefined && id === null) return undefined;
      if (!Array.isArray(item.fields) || !Array.isArray(item.hiddenFields)) return undefined;
      if (item.fields.length > MAX_FIELDS || item.hiddenFields.length > MAX_FIELDS) return undefined;
      const fields = item.fields.map(parseReviewField);
      const hiddenFields = item.hiddenFields.map(parseReviewField);
      if (fields.some((f) => f === null) || hiddenFields.some((f) => f === null)) return undefined;
      out.push({
        kind: "record_card",
        heading,
        title,
        id,
        fields: fields as ReviewField[],
        hiddenFields: hiddenFields as ReviewField[],
      });
      continue;
    }
    if (item.kind === "record_table") {
      const tableKey = cleanStr(item.tableKey, 80);
      const heading = cleanStr(item.heading, 80);
      if (tableKey === null || heading === null) return undefined;
      if (typeof item.rowCount !== "number" || !Number.isFinite(item.rowCount) || item.rowCount < 0) return undefined;
      if (typeof item.omittedCount !== "number" || !Number.isFinite(item.omittedCount) || item.omittedCount < 0) return undefined;
      if (typeof item.hiddenColumnCount !== "number" || !Number.isFinite(item.hiddenColumnCount) || item.hiddenColumnCount < 0) return undefined;
      if (!Array.isArray(item.shared) || item.shared.length > MAX_FIELDS) return undefined;
      if (!Array.isArray(item.columns) || item.columns.length > MAX_COLS) return undefined;
      if (!Array.isArray(item.allColumns) || item.allColumns.length > MAX_COLS) return undefined;
      if (!Array.isArray(item.rows) || item.rows.length > MAX_TABLE_ROWS) return undefined;
      const shared = item.shared.map(parseReviewField);
      const columns = item.columns.map(parseReviewColumn);
      const allColumns = item.allColumns.map(parseReviewColumn);
      if (shared.some((f) => f === null) || columns.some((c) => c === null) || allColumns.some((c) => c === null)) {
        return undefined;
      }
      const rows: { cells: Record<string, ReviewCell>; allFields: ReviewField[] }[] = [];
      for (const r of item.rows) {
        if (!isObj(r) || !isObj(r.cells) || !Array.isArray(r.allFields) || r.allFields.length > MAX_FIELDS) return undefined;
        const allFields = r.allFields.map(parseReviewField);
        if (allFields.some((f) => f === null)) return undefined;
        const cells: Record<string, ReviewCell> = {};
        for (const [ck, cv] of Object.entries(r.cells)) {
          if (!isObj(cv)) return undefined;
          const display = cv.display === null ? null : cleanStr(cv.display);
          if (cv.display !== null && display === null) return undefined;
          const tone = cleanOptTone(cv.tone);
          cells[visible(ck)] = {
            display,
            ...(tone !== undefined ? { tone } : {}),
            ...(cv.isNum === true ? { isNum: true } : {}),
            ...(cv.kind !== undefined ? { kind: cleanFieldKind(cv.kind) } : {}),
          };
        }
        rows.push({ cells, allFields: allFields as ReviewField[] });
      }
      let footer: { label: string; value: string; tone?: ReviewTone } | null = null;
      if (item.footer !== null && item.footer !== undefined) {
        if (!isObj(item.footer)) return undefined;
        const label = cleanStr(item.footer.label, 80);
        const value = cleanStr(item.footer.value, 80);
        if (label === null || value === null) return undefined;
        const tone = cleanOptTone(item.footer.tone);
        footer = { label, value, ...(tone !== undefined ? { tone } : {}) };
      }
      out.push({
        kind: "record_table",
        tableKey,
        heading,
        rowCount: Math.floor(item.rowCount),
        omittedCount: Math.floor(item.omittedCount),
        shared: shared as ReviewField[],
        columns: columns as ReviewColumn[],
        allColumns: allColumns as ReviewColumn[],
        hiddenColumnCount: Math.floor(item.hiddenColumnCount),
        rows,
        footer,
      });
      continue;
    }
    if (item.kind === "text") {
      const label = cleanStr(item.label, 80);
      if (label === null) return undefined;
      const value = item.value === null ? null : cleanStr(item.value);
      if (item.value !== null && value === null) return undefined;
      let before: string | null | undefined;
      if (item.before !== undefined) {
        if (item.before !== null && typeof item.before !== "string") return undefined;
        before = item.before === null ? null : cleanStr(item.before);
      }
      out.push({ kind: "text", label, value, ...(before !== undefined ? { before } : {}), diff: item.diff === true });
      continue;
    }
    return undefined;
  }
  return out;
}

/* ---- Deterministic derivation helpers ---- */

function humanizeKey(key: string): string {
  const words = key.replace(/_minor$/i, "").replace(/_/g, " ").trim();
  if (words === "") return key;
  return words.replace(/\b\w/g, (c) => c.toUpperCase());
}

function humanizeTable(table: string, count: number): string {
  const words = table.replace(/[._]/g, " ").trim();
  if (words === "") return "Records";
  const cap = words.charAt(0).toUpperCase() + words.slice(1);
  if (count !== 1) return cap;
  if (cap.endsWith("ies")) return `${cap.slice(0, -3)}y`;
  if (cap.endsWith("batches")) return cap.slice(0, -2);
  if (cap.endsWith("es") && /(?:sh|ch|x|z|s)es$/.test(cap)) return cap.slice(0, -2);
  if (cap.endsWith("s") && !cap.endsWith("ss")) return cap.slice(0, -1);
  return cap;
}

export function formatMinorUnits(minor: number, currency: string | null, signed = false): string {
  const major = minor / 100;
  const formatted = Math.abs(major).toLocaleString("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
  const sign = major < 0 ? "-" : signed && major > 0 ? "+" : "";
  return currency ? `${sign}${currency} ${formatted}` : `${sign}${formatted}`;
}

function formatNumber(n: number): string {
  return n.toLocaleString("en-US");
}

function scalarText(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (typeof value === "string") return visible(value);
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return visible(JSON.stringify(value));
}

function parseJsonSafe(raw: string): unknown {
  if (raw.trim() === "") return null;
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

const TITLE_KEYS = ["description", "title", "name", "label", "subject", "memo"];
const ID_KEYS = new Set(["record_id", "id"]);
const CODE_KEYS = new Set(["account_code", "code", "sku", "record_id", "entry_ref", "id"]);
const BADGE_KEYS = new Set(["stage", "status", "category", "type", "source", "mode", "priority"]);

function fieldKindFor(key: string, value: unknown): ReviewFieldKind {
  if (key.endsWith("_minor") && typeof value === "number") return "money";
  if (typeof value === "number") return "number";
  if (BADGE_KEYS.has(key)) return "badge";
  if (CODE_KEYS.has(key) || key.endsWith("_id") || key.endsWith("_ref")) return "code";
  if (key.endsWith("_date") || key === "date" || key.endsWith("_at")) return "date";
  return "text";
}

function formatScalarField(key: string, value: unknown, fallbackCurrency: string | null, omitCurrency = false): {
  display: string | null;
  kind: ReviewFieldKind;
  tone?: ReviewTone;
  isNum: boolean;
} {
  if (value === null || value === undefined) {
    return { display: null, kind: "text", isNum: false };
  }
  if (key.endsWith("_minor") && typeof value === "number" && Number.isFinite(value)) {
    const cur = omitCurrency ? null : fallbackCurrency;
    return {
      display: formatMinorUnits(value, cur, false),
      kind: "money",
      ...(value < 0 ? { tone: "fail" as const } : {}),
      isNum: true,
    };
  }
  if (typeof value === "number" && Number.isFinite(value)) {
    return { display: formatNumber(value), kind: "number", isNum: true };
  }
  return {
    display: scalarText(value),
    kind: fieldKindFor(key, value),
    isNum: false,
  };
}

function buildAllFields(row: Record<string, unknown>): ReviewField[] {
  return Object.keys(row)
    .slice(0, MAX_FIELDS)
    .map((key) => {
      const val = row[key];
      const text = val === null || val === undefined ? null : scalarText(val);
      return {
        key: visible(key),
        label: visible(key),
        value: text,
        kind: fieldKindFor(key, val),
        ...(key.endsWith("_minor") && typeof val === "number" && val < 0 ? { tone: "fail" as const } : {}),
      };
    });
}

function columnPriority(key: string): number {
  if (key === "account_code" || key === "code" || key === "sku") return 1;
  if (key === "name" || key === "title" || key === "label") return 2;
  if (key === "company" || key === "customer" || key === "vendor") return 3;
  if (key === "memo" || key === "description" || key === "note" || key === "summary") return 4;
  if (key === "stage" || key === "status" || key === "category" || key === "type") return 5;
  if (key.endsWith("_date") || key === "date") return 6;
  if (key.endsWith("_minor")) return 10;
  return 7;
}

interface BatchTotalHint {
  table: string;
  groupId: string;
  rowsCount: number;
  rawTotal: number;
}

function extractBatchHints(changes: StagedChange[]): {
  counts: Map<string, number>;
  totals: BatchTotalHint[];
  omittedMore: number;
} {
  const counts = new Map<string, number>();
  const totals: BatchTotalHint[] = [];
  let omittedMore = 0;
  for (const c of changes) {
    if (c.field.startsWith("rows.")) {
      const m = /^Records for (.+)$/.exec(c.label.trim());
      const n = Number(c.after);
      if (m && Number.isFinite(n) && n >= 0) counts.set(m[1].trim(), Math.floor(n));
    } else if (c.field.startsWith("total.")) {
      const m = /^Total for (.+) in (.+) \((\d+) rows\)$/.exec(c.label.trim());
      const n = Number(c.after);
      if (m && Number.isFinite(n)) {
        totals.push({
          groupId: m[1].trim(),
          table: m[2].trim(),
          rowsCount: Number(m[3]),
          rawTotal: n,
        });
      }
    } else if (c.field === "items.more") {
      const n = Number(c.after);
      if (Number.isFinite(n) && n > 0) omittedMore = Math.floor(n);
    }
  }
  return { counts, totals, omittedMore };
}

function buildRecordCardBlock(heading: string, row: Record<string, unknown>): ReviewBlock {
  const titleKey = TITLE_KEYS.find((k) => typeof row[k] === "string" && row[k]!.trim() !== "");
  const title = titleKey ? visible(String(row[titleKey])) : heading;
  const rawId = row.record_id ?? row.entry_ref ?? row.id ?? null;
  const id = rawId !== null && rawId !== undefined && String(rawId).trim() !== "" ? visible(String(rawId)) : null;
  const rowCurrency = typeof row.currency === "string" && row.currency.trim() !== "" ? visible(row.currency.trim()) : null;

  const fields: ReviewField[] = [];
  for (const key of Object.keys(row)) {
    if (fields.length >= MAX_FIELDS) break;
    if (key === titleKey || key === "record_id" || key === "entry_ref" || key === "id") continue;
    const val = row[key];
    if (val === null || val === undefined || val === "") continue;
    const fmt = formatScalarField(key, val, rowCurrency, false);
    fields.push({
      key: visible(key),
      label: visible(humanizeKey(key)),
      value: fmt.display,
      kind: fmt.kind,
      ...(fmt.tone ? { tone: fmt.tone } : {}),
    });
  }

  return {
    kind: "record_card",
    heading: visible(heading),
    title,
    id,
    fields,
    hiddenFields: buildAllFields(row),
  };
}

function buildRecordTableBlock(
  tableKey: string,
  rows: Record<string, unknown>[],
  totalHint: BatchTotalHint | undefined,
  extraOmitted: number,
  declaredCount?: number,
): ReviewBlock {
  const rowCount = declaredCount ?? rows.length;
  const displayRows = rows.slice(0, MAX_TABLE_ROWS);
  const omittedCount = Math.max(0, rows.length - displayRows.length) + extraOmitted;

  const allKeys = Array.from(new Set(displayRows.flatMap((r) => Object.keys(r)))).slice(0, MAX_FIELDS);
  const allNullKeys = new Set(
    allKeys.filter((k) => displayRows.every((r) => r[k] === null || r[k] === undefined || r[k] === "")),
  );

  // Constant non-null primitive fields shared by 100% of visible rows.
  const sharedKeys = new Set<string>();
  const shared: ReviewField[] = [];
  for (const k of allKeys) {
    if (allNullKeys.has(k)) continue;
    const first = displayRows[0][k];
    if (first !== null && first !== undefined && typeof first !== "object") {
      if (displayRows.every((r) => r[k] === first)) {
        sharedKeys.add(k);
        shared.push({
          key: visible(k),
          label: visible(humanizeKey(k)),
          value: scalarText(first),
          kind: fieldKindFor(k, first),
        });
      }
    }
  }

  // Exact *_minor clone suppression (e.g., base_minor === amount_minor on all rows).
  const redundantKeys = new Set<string>();
  if (allKeys.includes("amount_minor") && allKeys.includes("base_minor")) {
    if (displayRows.every((r) => r.amount_minor === r.base_minor)) {
      redundantKeys.add("base_minor");
    }
  }

  const sharedCurrencyVal = shared.find((f) => f.key === "currency")?.value ?? null;
  const fallbackCurrency =
    sharedCurrencyVal ??
    displayRows.map((r) => (typeof r.currency === "string" && r.currency.trim() !== "" ? visible(r.currency.trim()) : null)).find(Boolean) ??
    null;

  const varyingNonNullKeys = allKeys.filter((k) => !allNullKeys.has(k) && !sharedKeys.has(k));
  const rankedDefaults = varyingNonNullKeys
    .filter((k) => !redundantKeys.has(k) && !ID_KEYS.has(k))
    .sort((a, b) => columnPriority(a) - columnPriority(b));

  const fallbackCols =
    rankedDefaults.length > 0
      ? rankedDefaults.slice(0, MAX_DEFAULT_COLS)
      : varyingNonNullKeys.length > 0
        ? varyingNonNullKeys.slice(0, MAX_DEFAULT_COLS)
        : allKeys.slice(0, MAX_DEFAULT_COLS);

  const defaultColSet = new Set(fallbackCols);
  const allColOrder = [
    ...fallbackCols,
    ...varyingNonNullKeys.filter((k) => !defaultColSet.has(k)),
    ...allKeys.filter((k) => allNullKeys.has(k) && !defaultColSet.has(k)),
  ].slice(0, MAX_COLS);

  const toColumn = (k: string): ReviewColumn => {
    const sample = displayRows.map((r) => r[k]).find((v) => v !== null && v !== undefined);
    const isMinor = k.endsWith("_minor") && typeof sample === "number";
    const isNum = isMinor || typeof sample === "number";
    const suffix = isMinor && sharedCurrencyVal ? ` (${sharedCurrencyVal})` : "";
    return {
      key: visible(k),
      label: visible(`${humanizeKey(k)}${suffix}`),
      kind: fieldKindFor(k, sample),
      ...(isNum ? { isNum: true } : {}),
    };
  };

  const columns = fallbackCols.map(toColumn);
  const allColumns = allColOrder.map(toColumn);
  const hiddenColumnCount = Math.max(0, allKeys.filter((k) => !sharedKeys.has(k) && !defaultColSet.has(k)).length);

  const formattedRows = displayRows.map((row) => {
    const rowCur =
      sharedCurrencyVal ??
      (typeof row.currency === "string" && row.currency.trim() !== "" ? visible(row.currency.trim()) : fallbackCurrency);
    const cells: Record<string, ReviewCell> = {};
    for (const col of allColumns) {
      const rawVal = row[col.key];
      const fmt = formatScalarField(col.key, rawVal, rowCur, Boolean(sharedCurrencyVal));
      cells[col.key] = {
        display: fmt.display,
        kind: fmt.kind,
        isNum: fmt.isNum,
        ...(fmt.tone ? { tone: fmt.tone } : {}),
      };
    }
    return { cells, allFields: buildAllFields(row) };
  });

  let footer: { label: string; value: string; tone?: ReviewTone } | null = null;
  if (totalHint) {
    const hasMinorCol = allKeys.some((k) => k.endsWith("_minor") && displayRows.some((r) => typeof r[k] === "number"));
    const value = hasMinorCol
      ? formatMinorUnits(totalHint.rawTotal, fallbackCurrency, totalHint.rawTotal !== 0)
      : formatNumber(totalHint.rawTotal);
    footer = {
      label: visible(`Net total (${totalHint.rowsCount} rows)`),
      value: visible(value),
      tone: totalHint.rawTotal === 0 ? "ok" : "fail",
    };
  }

  return {
    kind: "record_table",
    tableKey: visible(tableKey),
    heading: visible(humanizeTable(tableKey, rowCount)),
    rowCount,
    omittedCount,
    shared,
    columns,
    allColumns,
    hiddenColumnCount,
    rows: formattedRows,
    footer,
  };
}

function unwrapBatchItem(item: unknown): { table: string; record: Record<string, unknown> } | null {
  if (!isObj(item)) return null;
  const table = typeof item.table === "string" && item.table.trim() !== "" ? item.table.trim() : "records";
  // Real `app_call` batches carry `{ table, record_id, profile }`; accept `record` and `data` wrappers as well.
  const inner = isObj(item.profile)
    ? item.profile
    : isObj(item.record)
      ? item.record
      : isObj(item.data)
        ? item.data
        : null;
  if (inner) {
    const merged: Record<string, unknown> = { ...inner };
    if (typeof item.record_id === "string" && item.record_id.trim() !== "" && !("record_id" in merged)) {
      merged.record_id = item.record_id;
    } else if (typeof item.id === "string" && item.id.trim() !== "" && !("id" in merged) && !("record_id" in merged)) {
      merged.id = item.id;
    }
    return { table, record: merged };
  }
  const copy: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(item)) {
    if (k !== "table") copy[k] = v;
  }
  return { table, record: copy };
}

function deriveBatchBlocks(write: StagedWrite, items: unknown[]): ReviewBlock[] | null {
  const groups = new Map<string, Record<string, unknown>[]>();
  for (const rawItem of items) {
    const entry = unwrapBatchItem(rawItem);
    if (!entry) continue;
    const list = groups.get(entry.table) ?? [];
    list.push(entry.record);
    groups.set(entry.table, list);
  }
  if (groups.size === 0) return null;

  const { counts, totals, omittedMore } = extractBatchHints(write.changes);
  const summaryCounts: { label: string; count: number }[] = [];
  for (const [table, list] of groups.entries()) {
    const n = counts.get(table) ?? list.length;
    summaryCounts.push({ label: visible(`${n} ${humanizeTable(table, n)}`), count: n });
  }

  const badges: { label: string; tone: ReviewTone }[] = [];
  for (const t of totals) {
    const groupRows = groups.get(t.table) ?? [];
    const cur =
      groupRows.map((r) => (typeof r.currency === "string" && r.currency.trim() !== "" ? visible(r.currency.trim()) : null)).find(Boolean) ??
      null;
    const hasMinor = groupRows.some((r) => Object.keys(r).some((k) => k.endsWith("_minor") && typeof r[k] === "number"));
    const amtText = hasMinor
      ? formatMinorUnits(t.rawTotal, cur, t.rawTotal !== 0)
      : formatNumber(t.rawTotal);
    badges.push(
      t.rawTotal === 0
        ? { label: visible(`Balanced · ${amtText}`), tone: "ok" }
        : { label: visible(`Off by ${amtText}`), tone: "fail" },
    );
  }

  const blocks: ReviewBlock[] = [{ kind: "summary", counts: summaryCounts, badges }];
  let firstTable = true;
  for (const [table, list] of groups.entries()) {
    const declaredCount = counts.get(table);
    const matchingTotal = totals.find((t) => t.table === table);
    if (list.length === 1 && !matchingTotal && (declaredCount === undefined || declaredCount === 1)) {
      blocks.push(buildRecordCardBlock(humanizeTable(table, 1), list[0]));
    } else {
      blocks.push(
        buildRecordTableBlock(
          table,
          list,
          matchingTotal,
          firstTable ? omittedMore : 0,
          declaredCount,
        ),
      );
      firstTable = false;
    }
  }
  return blocks;
}

function tryArrayOfObjects(value: string | null | undefined): Record<string, unknown>[] | null {
  if (!value || (!value.trim().startsWith("[") && !value.trim().startsWith("{"))) return null;
  const parsed = parseJsonSafe(value);
  if (Array.isArray(parsed) && parsed.length > 0 && parsed.every(isObj)) {
    return parsed;
  }
  return null;
}

const PROSE_FIELDS = new Set(["body", "message", "text", "caption", "content", "description", "notes", "summary"]);

function deriveRichChangeBlocks(write: StagedWrite, changes: StagedChange[], update: boolean): ReviewBlock[] | null {
  if (changes.length === 0) return null;

  const rawParsed = parseJsonSafe(write.raw);
  const rawObj = isObj(rawParsed) ? rawParsed : null;
  const rawProfile = rawObj && isObj(rawObj.profile) ? rawObj.profile : null;

  const currencyChange = changes.find((c) => c.field === "currency" && typeof c.after === "string");
  const rawCurrency =
    (currencyChange?.after ? visible(currencyChange.after.trim()) : null) ??
    (rawProfile && typeof rawProfile.currency === "string" ? visible(rawProfile.currency.trim()) : null) ??
    (rawObj && typeof rawObj.currency === "string" ? visible(rawObj.currency.trim()) : null) ??
    null;

  const hasMinorWithCurrency =
    rawCurrency !== null &&
    changes.some((c) => c.field.endsWith("_minor") && c.after !== null && c.after !== undefined && Number.isFinite(Number(c.after)));
  const hasArrayTable = changes.some((c) => tryArrayOfObjects(c.after) !== null);
  const hasLongProse = changes.some((c) => {
    const a = c.after ?? "";
    const b = c.before ?? "";
    return a.includes("\n") || b.includes("\n") || a.length >= 120 || b.length >= 120;
  });

  if (!hasMinorWithCurrency && !hasArrayTable && !hasLongProse) return null;

  const scalarFields: ReviewField[] = [];
  const tableBlocks: ReviewBlock[] = [];
  const textBlocks: ReviewBlock[] = [];

  for (const c of changes.slice(0, MAX_FIELDS)) {
    const label = c.label.trim() === "" ? visible(c.field) : visible(c.label);
    const arr = tryArrayOfObjects(c.after);
    if (arr) {
      tableBlocks.push(buildRecordTableBlock(c.field, arr, undefined, 0));
      continue;
    }

    const afterText = c.after === undefined ? null : c.after === null ? null : visible(c.after);
    const beforeText = c.before === undefined ? undefined : c.before === null ? null : visible(c.before);
    const isLong =
      (afterText !== null && (afterText.includes("\n") || afterText.length >= 120 || (hasLongProse && PROSE_FIELDS.has(c.field) && afterText.length > 50))) ||
      (beforeText !== undefined && beforeText !== null && (beforeText.includes("\n") || beforeText.length >= 120));

    if (isLong) {
      textBlocks.push({
        kind: "text",
        label,
        value: afterText,
        ...(update || beforeText !== undefined ? { before: beforeText ?? null, diff: true } : { diff: false }),
      });
      continue;
    }

    let formattedAfter = afterText;
    let formattedBefore = beforeText;
    let kind: ReviewFieldKind = c.field.endsWith("_minor") && rawCurrency ? "money" : "text";
    let tone: ReviewTone | undefined;
    if (c.field.endsWith("_minor") && rawCurrency) {
      if (afterText !== null && Number.isFinite(Number(afterText))) {
        const n = Number(afterText);
        formattedAfter = formatMinorUnits(n, rawCurrency, false);
        if (n < 0) tone = "fail";
      }
      if (beforeText !== undefined && beforeText !== null && Number.isFinite(Number(beforeText))) {
        formattedBefore = formatMinorUnits(Number(beforeText), rawCurrency, false);
      }
    }
    scalarFields.push({
      key: visible(c.field),
      label,
      value: formattedAfter,
      kind,
      ...(tone ? { tone } : {}),
      ...(update || formattedBefore !== undefined ? { before: formattedBefore ?? null } : {}),
    });
  }

  const out: ReviewBlock[] = [];
  if (scalarFields.length > 0) {
    out.push({
      kind: "record_card",
      heading: visible(write.target ? "Details" : "Summary"),
      title: visible(write.target?.label ?? write.title),
      id: write.target?.id ? visible(write.target.id) : null,
      fields: scalarFields,
      hiddenFields: [],
    });
  }
  out.push(...tableBlocks, ...textBlocks);
  return out.length > 0 ? out : null;
}

/**
 * Derive generic structured review blocks for a StagedWrite from server blocks (if provided)
 * or deterministically from `write.raw` + `write.changes`.
 * Returns `null` when the write should render via the standard scalar `<dl>` list.
 */
export function deriveReviewBlocks(
  write: StagedWrite,
  opts?: { changes?: StagedChange[]; update?: boolean },
): ReviewBlock[] | null {
  if (write.reviewBlocks && write.reviewBlocks.length > 0) {
    return write.reviewBlocks;
  }
  if (
    write.kind === "action_batch" ||
    write.kind === "share_request" ||
    write.kind === "access_request" ||
    write.kind === "reminder_propose" ||
    write.kind === "agent_profile_propose_create" ||
    write.kind === "connected_effect" ||
    write.kind === "cadence_cli" ||
    write.whatsapp != null
  ) {
    return null;
  }

  const parsedRaw = parseJsonSafe(write.raw);
  if (isObj(parsedRaw) && Array.isArray(parsedRaw.items) && parsedRaw.items.length > 0) {
    const batch = deriveBatchBlocks(write, parsedRaw.items);
    if (batch) return batch;
  }

  return deriveRichChangeBlocks(write, opts?.changes ?? write.changes, opts?.update ?? (write.target !== null && write.changesComplete));
}
