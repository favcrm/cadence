import type { ResourceRef } from "../assistantResourceNavigation";

export interface Action {
  id: string;
  description: string;
  effect: string;
  confirmation: string;
  availability: string;
}
export interface TagPreview {
  customer_label: string;
  before_tags: string[];
  after_tags: string[];
  expected_revision: number;
}
export interface RecordPreview {
  record_id: string;
  operation: "record.create" | "record.update";
  before: Record<string, unknown> | null;
  after: Record<string, unknown>;
  expected_revision: number;
}
export interface MediaQuote {
  schema: 1;
  currency: "USD";
  unit_price_micros: number;
  units: 1;
  total_price_micros: number;
  price_revision: string;
}
/** Frozen reference-edit card. `artifact_ref` is retained for approval
 *  equality and is never rendered as a link or as source facts. */
export interface MediaRefinePreview {
  asset_id: string;
  revision: number;
  sha256: string;
  title: string;
  artifact_ref: string;
  instructions: string;
  workflow: "refine-image";
  slot: string;
  model: string;
  quote: MediaQuote;
  estimate_micros: number;
  currency: "USD";
  allow_once: true;
}
export interface PermissionRequest {
  reason: string;
  scope: { install_id: string; context_id: string; action_id: string; resource_id: string };
  allow_always: boolean;
  // The server-stated lifetime of an "Always allow" grant (CAD-1868):
  // "installation" for a Standalone board's local operator, "session" for a
  // hosted owner. Absent on cards parked before it existed.
  allowAlwaysScope: "installation" | "session" | null;
  preview: TagPreview | null;
  recordPreview: RecordPreview | null;
  mediaPreview: MediaRefinePreview | null;
  // Host-owned discriminator: "record" for a declared record change,
  // "media_refine" for one frozen library reference edit; absent or null
  // is legacy. Any other value is rejected at parse time.
  previewKind: "record" | "legacy" | "media_refine";
}
export interface Operation {
  id: string;
  action_id: string;
  status: "pending_permission" | "running" | "succeeded" | "denied" | "failed" | "unknown";
  revision: number;
  summary: string;
  result: unknown;
  resource_refs: ResourceRef[];
  permission_request: PermissionRequest | null;
  error: string | null;
}
export interface Permission {
  id: string;
  action_id: string;
  resource_id: string;
  effect: "allow" | "deny";
  revision: number;
  state: "active" | "revoked";
  scope_label: string;
  semantics_digest: string;
}

const statuses = new Set(["pending_permission", "running", "succeeded", "denied", "failed", "unknown"]);
/** Statuses that stay visible outside the completed-history disclosure:
 *  anything still actionable, in flight, failed or indeterminate. */
const ACTIVE_STATUSES = new Set(["pending_permission", "running", "failed", "unknown"]);
export const isActiveOperation = (operation: Operation): boolean => ACTIVE_STATUSES.has(operation.status);
export function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
}
function text(value: unknown, max = 500): string | null {
  return typeof value === "string" && value.length > 0 && value.length <= max ? value : null;
}
export function parseAction(value: unknown): Action | null {
  const v = record(value);
  if (!v || !text(v.id, 64) || !text(v.description, 300)) return null;
  return {
    id: v.id as string,
    description: v.description as string,
    effect: text(v.effect, 80) ?? "",
    confirmation: text(v.confirmation, 80) ?? "",
    availability: text(v.availability, 120) ?? "",
  };
}
export function parseRef(value: unknown): ResourceRef | null {
  const v = record(value);
  if (!v || !text(v.kind, 40) || !text(v.id, 128) || !text(v.label, 160)) return null;
  return { kind: v.kind as string, id: v.id as string, label: v.label as string };
}
export function parseTagPreview(value: unknown): TagPreview | null {
  const preview = record(value);
  if (!preview || text(preview.customer_label, 160) === null ||
      !Number.isSafeInteger(preview.expected_revision) || (preview.expected_revision as number) < 1 ||
      !Array.isArray(preview.before_tags) || !Array.isArray(preview.after_tags) ||
      preview.before_tags.length > 16 || preview.after_tags.length > 16) return null;
  const validTags = (tags: unknown[]) => tags.every((tag) => typeof tag === "string" && tag.length > 0 && tag.length <= 40);
  if (!validTags(preview.before_tags) || !validTags(preview.after_tags)) return null;
  return {
    customer_label: preview.customer_label as string,
    before_tags: preview.before_tags as string[],
    after_tags: preview.after_tags as string[],
    expected_revision: preview.expected_revision as number,
  };
}
export const RECORD_FIELDS = ["display_name", "email", "phone", "tags", "source"] as const;
// The typed preview of a declared record change. Only the host's known
// customer fields are kept; anything else in the payload is ignored, never
// rendered. Returns null unless the shape is exact.
export function parseRecordProfile(value: unknown): Record<string, unknown> | null {
  const profile = record(value);
  if (!profile) return null;
  const out: Record<string, unknown> = {};
  for (const field of RECORD_FIELDS) {
    const raw = profile[field];
    if (raw === undefined || raw === null) continue;
    if (field === "tags") {
      if (!Array.isArray(raw) || raw.length > 16 || !raw.every((tag) => typeof tag === "string" && tag.length > 0 && [...tag].length <= 40)) return null;
      out.tags = raw;
    } else {
      if (text(raw, 320) === null) return null;
      out[field] = raw;
    }
  }
  return out;
}
// Plain text only (React escapes it). An absent or empty field shows "None".
export function recordFieldText(profile: Record<string, unknown> | null, field: string): string {
  const value = profile?.[field];
  if (Array.isArray(value)) return value.length ? value.join(", ") : "None";
  return typeof value === "string" && value.length > 0 ? value : "None";
}
export function parseRecordPreview(value: unknown): RecordPreview | null {
  const preview = record(value);
  if (!preview || text(preview.record_id, 64) === null ||
      (preview.operation !== "record.create" && preview.operation !== "record.update") ||
      !Number.isSafeInteger(preview.expected_revision) || (preview.expected_revision as number) < 1) return null;
  const after = parseRecordProfile(preview.after);
  if (after === null) return null;
  const before = preview.before === null ? null : parseRecordProfile(preview.before);
  if (preview.before !== null && before === null) return null;
  return {
    record_id: preview.record_id as string,
    operation: preview.operation,
    before,
    after,
    expected_revision: preview.expected_revision as number,
  };
}
const MEDIA_PREVIEW_KEYS = ["asset_id", "revision", "sha256", "title", "artifact_ref", "instructions", "workflow", "slot", "model", "quote", "estimate_micros", "currency", "allow_once"] as const;
const MEDIA_QUOTE_KEYS = ["schema", "currency", "unit_price_micros", "units", "total_price_micros", "price_revision"] as const;
export const MEDIA_INSTRUCTION_LIMIT = 2000;
function closedKeys(value: Record<string, unknown>, keys: readonly string[]): boolean {
  const seen = Object.keys(value);
  return seen.length === keys.length && keys.every((key) => seen.includes(key));
}
function usdMicros(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 1 && value <= 1_000_000_000 ? value : null;
}
export function formatUsdMicros(micros: number): string {
  const whole = Math.floor(micros / 1_000_000);
  const fraction = String(micros % 1_000_000).padStart(6, "0");
  return `USD ${whole}.${fraction}`;
}
export function parseMediaRefinePreview(value: unknown): MediaRefinePreview | null {
  const preview = record(value);
  const quote = record(preview?.quote);
  if (!preview || !quote || !closedKeys(preview, MEDIA_PREVIEW_KEYS) || !closedKeys(quote, MEDIA_QUOTE_KEYS)) return null;
  const assetId = text(preview.asset_id, 64);
  const sha = text(preview.sha256, 71);
  const title = text(preview.title, 200);
  const artifact = text(preview.artifact_ref, 256);
  const instructions = text(preview.instructions, MEDIA_INSTRUCTION_LIMIT);
  const slot = text(preview.slot, 64);
  const model = text(preview.model, 80);
  const revision = preview.revision;
  const estimate = usdMicros(preview.estimate_micros);
  const unit = usdMicros(quote.unit_price_micros);
  const total = usdMicros(quote.total_price_micros);
  const priceRevision = text(quote.price_revision, 128);
  if (assetId === null || sha === null || sha.length !== 71 || !sha.startsWith("sha256:") ||
      title === null || artifact === null || instructions === null || slot === null || model === null ||
      preview.workflow !== "refine-image" || preview.currency !== "USD" || preview.allow_once !== true ||
      !Number.isSafeInteger(revision) || (revision as number) < 1 ||
      estimate === null || unit === null || total === null || priceRevision === null ||
      quote.schema !== 1 || quote.currency !== "USD" || quote.units !== 1 ||
      estimate !== total || unit !== total) return null;
  return {
    asset_id: assetId,
    revision: revision as number,
    sha256: sha,
    title,
    artifact_ref: artifact,
    instructions,
    workflow: "refine-image",
    slot,
    model,
    quote: { schema: 1, currency: "USD", unit_price_micros: unit, units: 1, total_price_micros: total, price_revision: priceRevision },
    estimate_micros: estimate,
    currency: "USD",
    allow_once: true,
  };
}
export function parsePermissionRequest(value: unknown): PermissionRequest | null {
  const v = record(value);
  const scope = record(v?.scope);
  if (!v || !scope || typeof v.allow_always !== "boolean") return null;
  if (v.preview_kind !== undefined && v.preview_kind !== null && v.preview_kind !== "record" && v.preview_kind !== "media_refine") return null;
  if (v.allow_always_scope !== undefined && v.allow_always_scope !== "installation" && v.allow_always_scope !== "session") return null;
  const fields = [scope.install_id, scope.context_id, scope.action_id, scope.resource_id];
  if (!fields.every((field) => typeof field === "string" && field.length > 0 && field.length <= 128)) return null;
  const reason = text(v.reason, 300);
  if (reason === null) return null;
  const mediaPreview = v.preview_kind === "media_refine" ? parseMediaRefinePreview(v.preview) : null;
  if (v.preview_kind === "media_refine" && mediaPreview === null) return null;
  return {
    reason,
    scope: {
      install_id: scope.install_id as string,
      context_id: scope.context_id as string,
      action_id: scope.action_id as string,
      resource_id: scope.resource_id as string,
    },
    allow_always: v.allow_always,
    allowAlwaysScope: v.allow_always_scope === "installation" || v.allow_always_scope === "session" ? v.allow_always_scope : null,
    preview: v.preview_kind === "media_refine" ? null : parseTagPreview(v.preview),
    recordPreview: v.preview_kind === "media_refine" ? null : parseRecordPreview(v.preview),
    mediaPreview,
    previewKind: v.preview_kind === "record" ? "record" : v.preview_kind === "media_refine" ? "media_refine" : "legacy",
  };
}
export function parseOperation(value: unknown): Operation | null {
  const v = record(value);
  if (!v || !text(v.id, 128) || !text(v.action_id, 64) || typeof v.status !== "string" || !statuses.has(v.status) ||
      !Number.isSafeInteger(v.revision) || !text(v.summary, 500) || !Array.isArray(v.resource_refs)) return null;
  const refs = v.resource_refs.map(parseRef);
  if (refs.some((ref) => ref === null)) return null;
  const request = v.permission_request == null ? null : parsePermissionRequest(v.permission_request);
  if (v.permission_request != null && request === null) return null;
  return {
    id: v.id as string,
    action_id: v.action_id as string,
    status: v.status as Operation["status"],
    revision: v.revision as number,
    summary: v.summary as string,
    result: v.result,
    resource_refs: refs as ResourceRef[],
    permission_request: request,
    error: text(v.error, 500),
  };
}
export function matchesPrepareReceipt(value: unknown, installId: string, contextId: string, input: { asset_id: string; revision: number; sha256: string; instructions: string }): boolean {
  const operation = parseOperation(value);
  if (!operation || operation.action_id !== "media.refine.prepare" || operation.revision < 1) return false;
  if (operation.status !== "pending_permission") return true;
  const request = operation.permission_request;
  const preview = request?.mediaPreview;
  return request !== null && !request.allow_always && request.scope.install_id === installId &&
    request.scope.context_id === contextId && request.scope.action_id === "media.refine.prepare" &&
    request.scope.resource_id === input.asset_id && preview !== null && preview !== undefined &&
    preview.asset_id === input.asset_id && preview.revision === input.revision &&
    preview.sha256 === input.sha256 && preview.instructions === input.instructions;
}

export interface PrepareCapability {
  maxBytes: number;
  sourceMediaTypes: string[];
}
export function parsePermission(value: unknown): Permission | null {
  const v = record(value);
  if (!v || !text(v.id, 128) || !text(v.action_id, 64) || !text(v.resource_id, 128) ||
      (v.effect !== "allow" && v.effect !== "deny") || !Number.isSafeInteger(v.revision) ||
      (v.state !== "active" && v.state !== "revoked") || !text(v.scope_label, 200) || !text(v.semantics_digest, 128)) return null;
  return {
    id: v.id as string,
    action_id: v.action_id as string,
    resource_id: v.resource_id as string,
    effect: v.effect,
    revision: v.revision as number,
    state: v.state,
    scope_label: v.scope_label as string,
    semantics_digest: v.semantics_digest as string,
  };
}

export function availabilityLabel(value: string): { label: string; available: boolean; detail: string | null } {
  const state = value.trim().toLowerCase().replaceAll("-", "_");
  if (state === "available") return { label: "Available", available: true, detail: null };
  if (state === "requires_context" || state === "context_required") return { label: "Select a context", available: false, detail: null };
  if (state.includes("setup") || state.includes("connect")) return { label: "Setup required", available: false, detail: value.slice(0, 120) };
  if (state.includes("unavailable") || state === "disabled") return { label: "Unavailable", available: false, detail: value.slice(0, 120) };
  return { label: "Availability unknown", available: false, detail: null };
}

export function resultValues(value: unknown, depth = 0): Array<[string, string]> {
  if (depth > 2) return [];
  const v = record(value);
  if (!v) return [];
  const rows: Array<[string, string]> = [];
  for (const [key, entry] of Object.entries(v).slice(0, 8)) {
    if (/token|secret|credential|authorization|html|url|email|phone|address|identity|consent|input|payload/i.test(key)) continue;
    if (typeof entry === "string" || typeof entry === "number" || typeof entry === "boolean") {
      rows.push([key.replaceAll("_", " "), String(entry).slice(0, 240)]);
    } else if (Array.isArray(entry) && entry.length <= 8 && entry.every((item) => ["string", "number", "boolean"].includes(typeof item))) {
      rows.push([key.replaceAll("_", " "), entry.map(String).join(", ").slice(0, 240)]);
    }
  }
  return rows;
}

/** Actions the operator may allow always, each with the label that states
 *  the grant's real scope: tags per customer, the paid Social actions for the
 *  whole installation (CAD-1852), and library image refine while the granting
 *  owner stays signed in on this board (CAD-1868). */
export const STANDING_LABELS: Readonly<Record<string, string>> = {
  "customer.tags.update": "Always allow for this customer",
  "social.posts.fetch": "Always allow — any post in this installation",
  "social.draft.create": "Always allow — any post in this installation",
  "media.refine.prepare": "Always allow image edits while I'm signed in",
};
/** The button label for this card: the server's stated lifetime wins; a card
 *  without one keeps the hosted wording. */
export function standingLabel(request: PermissionRequest, actionId: string): string {
  if (actionId === "media.refine.prepare" && request.allowAlwaysScope === "installation") {
    return "Always allow image edits — this installation";
  }
  return STANDING_LABELS[actionId];
}
