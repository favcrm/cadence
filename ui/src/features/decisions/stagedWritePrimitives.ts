/**
 * Low-level parsing primitives for staged owner decision rows (`GET /api/assist/actions`).
 */

import { safeTrashFrom } from "../wiki/wire";
import { visible } from "./reviewBlockModel";
import type {
  ConnectedPreview,
  GrantSuggestion,
  StagedChange,
  StagedOrigin,
  StagedProposer,
  StagedResult,
  StagedWrite,
} from "./stagedWriteTypes";

export type StagedWriteBase = Pick<
  StagedWrite,
  "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer"
>;

/** AOS-647 caps a preview at 12 fields of 2,000 characters; the board holds it to the same. */
const PREVIEW_FIELDS_MAX = 12;
const PREVIEW_VALUE_MAX = 2000;

/** The row's `input.preview`, or undefined when it is absent or malformed (the args fallback stays). */
export function parsePreview(value: unknown): ConnectedPreview | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const p = value as Record<string, unknown>;
  const kind = p.kind === "email" || p.kind === "message" || p.kind === "fields" ? p.kind : null;
  if (kind === null || !Array.isArray(p.fields)) return undefined;
  const fields: ConnectedPreview["fields"] = [];
  for (const f of p.fields.slice(0, PREVIEW_FIELDS_MAX)) {
    if (typeof f !== "object" || f === null) return undefined;
    const field = f as Record<string, unknown>;
    if (typeof field.label !== "string" || typeof field.value !== "string") return undefined;
    fields.push({
      role: typeof field.role === "string" ? field.role : "",
      label: field.label.slice(0, 80),
      value: field.value.slice(0, PREVIEW_VALUE_MAX),
    });
  }
  const text = (v: unknown) => (typeof v === "string" && v.trim() !== "" ? v.slice(0, 200) : null);
  return { title: text(p.title), toolkitLabel: text(p.toolkit_label), account: text(p.account), kind, fields };
}

export const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

export const str = (v: unknown): string | null => (typeof v === "string" && v.trim() !== "" ? v : null);

export function strList(v: unknown): string[] {
  if (!Array.isArray(v)) return [];
  const out: string[] = [];
  for (const item of v) {
    const s = str(item);
    if (s !== null) out.push(visible(s.trim()));
  }
  return out;
}

/** A value shown as data: strings as they are, structures as JSON text. */
export function valueText(v: unknown): string | null | undefined {
  if (v === undefined) return undefined;
  if (v === null) return null;
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  try {
    return JSON.stringify(v);
  } catch {
    return undefined;
  }
}

export function parseChange(v: unknown): StagedChange | null {
  if (!isRecord(v)) return null;
  // A name is data: any string, even a blank one, never a reason to drop the row.
  const field = typeof v.field === "string" ? v.field : null;
  const label = typeof v.label === "string" ? v.label : field;
  const kind = v.kind;
  if (field === null || label === null) return null;
  if (kind !== "changed" && kind !== "added" && kind !== "removed") return null;
  return { field, label, kind, before: valueText(v.before), after: valueText(v.after) };
}

export function parseOrigin(v: unknown): StagedOrigin | null {
  if (!isRecord(v)) return null;
  const via = str(v.via);
  const kind = str(v.kind);
  const label = str(v.label);
  if (via === null || kind === null || label === null) return null;
  return { via, kind, label, ...(str(v.actor) ? { actor: str(v.actor)! } : {}) };
}

export function parseProposer(v: unknown): StagedProposer | null {
  if (!isRecord(v) || (v.scope !== "workspace" && v.scope !== "personal")) return null;
  const label = str(v.label);
  return label === null ? null : { scope: v.scope, label };
}

export function parseResult(v: unknown): StagedResult | null | "invalid" {
  if (v === undefined || v === null) return null;
  if (!isRecord(v) || typeof v.ok !== "boolean") return "invalid";
  const record = isRecord(v.record)
    ? {
        ...(str(v.record.id) ? { id: str(v.record.id)! } : {}),
        ...(typeof v.record.revision === "number" ? { revision: v.record.revision } : {}),
      }
    : undefined;
  const ticket = isRecord(v.ticket) ? str(v.ticket.id) : null;
  const rawTrash = str(v.archived_trash);
  const archivedTrash = rawTrash !== null && safeTrashFrom(rawTrash) ? visible(rawTrash) : undefined;
  return {
    ok: v.ok,
    ...(typeof v.created === "boolean" ? { created: v.created } : {}),
    ...(str(v.code) ? { code: str(v.code)! } : {}),
    ...(v.retry === true ? { retry: true } : {}),
    ...(record ? { record } : {}),
    ...(ticket ? { ticket } : {}),
    ...(str(v.grant_id) ? { grantId: str(v.grant_id)! } : {}),
    ...(archivedTrash !== undefined ? { archivedTrash } : {}),
  };
}

export function parseGrantSuggestion(v: unknown): GrantSuggestion | undefined {
  if (!isRecord(v)) return undefined;
  const app = str(v.app);
  const operation = str(v.operation);
  const target_table = str(v.target_table);
  if (!app || !operation || !target_table) return undefined;
  const scope: Record<string, string | number | boolean> = {};
  if (isRecord(v.scope)) {
    for (const [k, val] of Object.entries(v.scope)) {
      if (typeof val === "string" || typeof val === "number" || typeof val === "boolean") {
        scope[k] = val;
      }
    }
  }
  const defaultTtl =
    typeof v.default_ttl_seconds === "number" && Number.isFinite(v.default_ttl_seconds) && v.default_ttl_seconds >= 60
      ? Math.floor(v.default_ttl_seconds)
      : 86_400;
  return {
    app,
    operation,
    target_table,
    scope,
    ...(typeof v.max_lines === "number" && Number.isFinite(v.max_lines) ? { max_lines: Math.floor(v.max_lines) } : {}),
    ...(typeof v.max_amount_minor === "number" && Number.isFinite(v.max_amount_minor)
      ? { max_amount_minor: Math.floor(v.max_amount_minor) }
      : {}),
    default_ttl_seconds: defaultTtl,
  };
}

export function parseConsent(v: unknown): [string, string][] | null {
  if (!isRecord(v)) return null;
  const entries = Object.entries(v).flatMap(([k, val]): [string, string][] => {
    const text = valueText(val);
    return typeof text === "string" ? [[k, text]] : [];
  });
  return entries.length > 0 ? entries : null;
}

/** The stored call as text: pretty JSON when it is JSON, else exactly as stored. */
export function rawText(args: unknown): string {
  if (typeof args === "string") {
    try {
      return JSON.stringify(JSON.parse(args), null, 2);
    } catch {
      return args;
    }
  }
  try {
    return JSON.stringify(args, null, 2) ?? "";
  } catch {
    return "";
  }
}
