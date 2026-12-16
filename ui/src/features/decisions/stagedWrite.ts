/**
 * CAD-2186: the owner's decisions from `GET /api/assist/actions`, read into
 * one shape the To do rail and the detail share.
 *
 * Staged kinds: `cadence_cli` (AOS-679, a hosted Cadence CLI write), `app_call` (a record write staged from the hosted
 * CLI or chat) and `board_create_issue` (the assistant proposing an issue).
 * A row that does not parse is not renderable: it is dropped, never shown as
 * a decision and never read as success. A `app_call` row without the new
 * summary fields (an API that predates them) keeps a safe fallback: its own
 * `subject` sentence and the raw call, with the summary marked incomplete.
 */

import { optionsLine } from "../canvas/viewParams";
import { parseAccessInput, type AccessInput } from "../home/accessRequest";
import { parseShareInput, type ShareInput } from "../home/shareRequest";
import { safeTrashFrom } from "../wiki/wire";
import { parseBatchSummary, type StagedBatch } from "./actionBatch";
import { describeMcpActivity, type McpActivity } from "./mcpActivity";
import { parseReviewBlocks, visible, type ReviewBlock } from "./reviewBlockModel";

export { visible, type ReviewBlock };

export type StagedStatus = "pending" | "approved" | "denied";
/** What the owner sees: a failed apply is `approved` with `result.ok === false`. */
/** `unconfirmed`: approved, but the row carries no `result.ok === true` to say it applied. */
export type StagedOutcome = "pending" | "applied" | "failed" | "denied" | "unconfirmed";

export interface StagedChange {
  field: string;
  label: string;
  kind: "changed" | "added" | "removed";
  /** `undefined`: the API did not say; `null`: the value is empty. */
  before?: string | null;
  after?: string | null;
}

export interface StagedOrigin {
  via: string;
  kind: string;
  label: string;
  actor?: string;
}

export interface StagedProposer {
  scope: "workspace" | "personal";
  label: string;
}

export interface StagedResult {
  ok: boolean;
  created?: boolean;
  code?: string;
  /** The board kept the row pending because the attempt did not settle. */
  retry?: boolean;
  record?: { id?: string; revision?: number };
  /** `board_create_issue`: the ticket it made. */
  ticket?: string;
  /** AOS-872: standing grant id when an approval created or auto-applied under a grant. */
  grantId?: string;
  /** CAD-3115: `.trash/<id>/<path>` landing path when an update archived a superseded snapshot. */
  archivedTrash?: string;
}

export interface GrantSuggestion {
  app: string;
  operation: string;
  target_table: string;
  scope: Record<string, string | number | boolean>;
  max_lines?: number;
  max_amount_minor?: number;
  default_ttl_seconds: number;
}

export interface StagedWhatsApp {
  operation: string;
  provider: "linked" | "official" | null;
  providerLabel: "Linked Device" | "Official API" | null;
  category: "message" | "broadcast" | "handoff" | "lifecycle";
  destructive: boolean;
  warning: string | null;
  attachment: { summary: string; sha256: string | null } | null;
}

export type ReminderInput =
  | ({ text: string; timezone: string } & (
      | { at: string }
      | { weekday: number; hour: number; minute: number }
    ))
  | { text: string; when: { kind: "ticket_status"; issueId: string; toStatus: string }; already_at_target: boolean };

export interface AgentProfileCreateSkillDraftPin {
  name: string;
  revision: number | null;
  digest: string | null;
}

export interface AgentProfileCreateKnowledgeFile {
  path: string;
  summary: string | null;
}

export interface AgentProfileCreateProposal {
  alias: string;
  name: string | null;
  catalogue: string | null;
  role: string | null;
  defaultProject: string | null;
  allowedApps: string[];
  allowedCallers: string[];
  skills: string[];
  approveSkillDrafts: AgentProfileCreateSkillDraftPin[];
  knowledgeFiles: AgentProfileCreateKnowledgeFile[];
  enabledTools: string[];
  appLinks: string[];
  responsibilities: string | null;
  model: string | null;
  reason: string | null;
}

export interface StagedWrite {
  id: string;
  kind:
    | "app_call"
    | "create_issue"
    | "connected_effect"
    | "cadence_cli"
    | "custom_mcp_effect"
    | "share_request"
    | "access_request"
    | "action_batch"
    | "reminder_propose"
    | "agent_profile_propose_create"
    | "agent_knowledge_propose_write";
  status: StagedStatus;
  /** True only for actions staged with the external decision fence. */
  externalApprovalReceipts?: boolean;
  createdAt: number;
  decidedAt: number | null;
  title: string;
  /** App label ("CRM"); `null` when the API does not name one. */
  app: string | null;
  target: { kind: string; label: string; id: string | null } | null;
  changes: StagedChange[];
  unchangedCount: number;
  /** False when the summary may not cover everything the call carries. */
  changesComplete: boolean;
  reason: string | null;
  consent: [string, string][] | null;
  effects: string[];
  /** The exact stored call, shown only under Show raw. */
  raw: string;
  origin: StagedOrigin | null;
  source?: { kind: "endpoint_delivery"; endpoint_id: string; delivery_id: string };
  proposer: StagedProposer | null;
  result: StagedResult | null;
  /** Optional owner note recorded when denying a request. */
  decisionReason?: string | null;
  /** The record behind "Open record", when the API names a link. */
  recordLink: string | null;
  /** `cadence_cli` (AOS-679): a hosted Cadence CLI write staged for the owner. Display text is made visible (see `visible`). */
  cli?: { verb: string; summary: string | null; requestedBy: string | null };
  /** `app_call` for `waba` / `whatsapp.*` operations. */
  whatsapp?: StagedWhatsApp | null;
  reminder?: ReminderInput;
  agentProfileCreate?: AgentProfileCreateProposal;
  /** AOS-711 `share_request`: a member's ask for an owner-only report. Decided through the share-request routes, never approve/deny. */
  share?: ShareInput;
  /** AOS-816 `access_request`: a member's ask for project membership or a wiki path grant. */
  access?: AccessInput;
  /** `share_request` / `access_request`: the owner who decided, once decided. */
  decidedBy?: string | null;
  /** `connected_effect`: the draft or send a connected tool would make. */
  connected: {
    effect: "draft" | "send";
    slug: string;
    toolkit: string;
    account: string;
    /** AOS-647/CAD-2441: display-only fields; `args` (in `raw`) is what runs. */
    preview?: ConnectedPreview;
  } | null;
  /** `custom_mcp_effect`: an owner-approved remote Custom MCP tool call pinned to snapshot_revision. */
  customMcp?: {
    connectionId: string;
    connectionName: string;
    endpointHost: string;
    tool: string;
    snapshotRevision: number;
    preview?: ConnectedPreview;
    activity?: McpActivity;
  } | null;
  /** AOS-779 `action_batch`: grouped staged items sharing one approval card. */
  batch?: StagedBatch | null;
  /** Server-supplied or derived generic review blocks for rich payloads. */
  reviewBlocks?: ReviewBlock[];
  /** AOS-872: whether the owner may approve this item with a standing "Always" grant. */
  canAlwaysGrant?: boolean;
  /** AOS-872: server-derived bounded grant suggestion previewed before confirmation. */
  grantSuggestion?: GrantSuggestion;
}

/** A connected effect's display preview (AOS-647). Every value is untrusted text. */
export interface ConnectedPreview {
  title: string | null;
  toolkitLabel: string | null;
  /** The sending account the preview names (CAD-2463). */
  account: string | null;
  kind: "email" | "message" | "fields";
  fields: { role: string; label: string; value: string }[];
}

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

const STATUSES: readonly string[] = ["pending", "approved", "denied"];

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

const str = (v: unknown): string | null => (typeof v === "string" && v.trim() !== "" ? v : null);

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

function parseChange(v: unknown): StagedChange | null {
  if (!isRecord(v)) return null;
  // A name is data: any string, even a blank one, never a reason to drop the row.
  const field = typeof v.field === "string" ? v.field : null;
  const label = typeof v.label === "string" ? v.label : field;
  const kind = v.kind;
  if (field === null || label === null) return null;
  if (kind !== "changed" && kind !== "added" && kind !== "removed") return null;
  return { field, label, kind, before: valueText(v.before), after: valueText(v.after) };
}

function parseOrigin(v: unknown): StagedOrigin | null {
  if (!isRecord(v)) return null;
  const via = str(v.via);
  const kind = str(v.kind);
  const label = str(v.label);
  if (via === null || kind === null || label === null) return null;
  return { via, kind, label, ...(str(v.actor) ? { actor: str(v.actor)! } : {}) };
}

function parseProposer(v: unknown): StagedProposer | null {
  if (!isRecord(v) || (v.scope !== "workspace" && v.scope !== "personal")) return null;
  const label = str(v.label);
  return label === null ? null : { scope: v.scope, label };
}

function parseResult(v: unknown): StagedResult | null | "invalid" {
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

function parseGrantSuggestion(v: unknown): GrantSuggestion | undefined {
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

function parseConsent(v: unknown): [string, string][] | null {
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

function normalizeWhatsAppChanges(changes: StagedChange[], isWhatsApp: boolean): StagedChange[] {
  if (!isWhatsApp) return changes;
  return changes.map((c) => {
    const field = visible(c.field);
    const label = visible(c.label);
    const rawBefore = typeof c.before === "string" ? visible(c.before) : c.before;
    let rawAfter = typeof c.after === "string" ? visible(c.after) : c.after;
    if (field === "provider" && (rawAfter === "linked" || rawAfter === "official")) {
      rawAfter = rawAfter === "linked" ? "Linked Device" : "Official API";
    }
    return {
      field,
      label,
      kind: c.kind,
      ...(rawBefore !== undefined ? { before: rawBefore } : {}),
      ...(rawAfter !== undefined ? { after: rawAfter } : {}),
    };
  });
}

function parseStagedWhatsApp(input: Record<string, unknown>, rawChanges: StagedChange[]): StagedWhatsApp | null {
  const operation = str(input.operation);
  if (!operation || !operation.startsWith("whatsapp.")) return null;
  let parsedArgs: Record<string, unknown> | null = null;
  if (typeof input.args === "string") {
    try {
      const candidate: unknown = JSON.parse(input.args);
      if (isRecord(candidate)) parsedArgs = candidate;
    } catch {
      parsedArgs = null;
    }
  } else if (isRecord(input.args)) {
    parsedArgs = input.args;
  }
  const providerRaw =
    rawChanges.find((c) => c.field === "provider")?.after ??
    (parsedArgs ? str(parsedArgs.provider) : null);
  const provider = providerRaw === "linked" || providerRaw === "official" ? providerRaw : null;
  const providerLabel = provider === "linked" ? "Linked Device" : provider === "official" ? "Official API" : null;
  const category: StagedWhatsApp["category"] =
    operation === "whatsapp.broadcast.stage" ||
    operation === "whatsapp.broadcast.test.stage" ||
    operation === "whatsapp.broadcast.stop.stage"
      ? "broadcast"
      : operation === "whatsapp.handoff.stage"
        ? "handoff"
        : operation === "whatsapp.connect" ||
            operation === "whatsapp.start" ||
            operation === "whatsapp.stop" ||
            operation === "whatsapp.disconnect" ||
            operation === "whatsapp.link" ||
            operation === "whatsapp.rescope"
          ? "lifecycle"
          : "message";
  let warning: string | null = null;
  if (operation === "whatsapp.disconnect") {
    warning = "Disconnecting wipes or revokes this WhatsApp connection and stops inbound/outbound messaging until re-paired or re-linked.";
  } else if (operation === "whatsapp.stop") {
    warning = "Stopping pauses live WhatsApp messaging for this workspace until started again.";
  } else if (operation === "whatsapp.broadcast.stage") {
    warning = "Approving sends this broadcast to all matched WhatsApp recipients. This cannot be undone.";
  } else if (operation === "whatsapp.broadcast.stop.stage") {
    warning = "Approving stops the running WhatsApp broadcast immediately.";
  } else if (operation === "whatsapp.link" || operation === "whatsapp.rescope") {
    warning = "Approving changes the Official WhatsApp connection binding for this workspace.";
  }
  const attChange = rawChanges.find((c) => c.field === "attachment" && typeof c.after === "string" && c.after !== "");
  const shaChange = rawChanges.find((c) => c.field === "attachment_sha256" && typeof c.after === "string" && c.after !== "");
  return {
    operation,
    provider,
    providerLabel,
    category,
    destructive: warning !== null,
    warning,
    attachment: attChange?.after
      ? { summary: visible(attChange.after), sha256: shaChange?.after ? visible(shaChange.after) : null }
      : null,
  };
}

function parseAppCall(base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : {};
  const origin = parseOrigin(row.origin);
  const canAlwaysGrant = row.can_always_grant === true || row.canAlwaysGrant === true;
  const grantSuggestion = parseGrantSuggestion(row.grant_suggestion ?? row.grantSuggestion);
  const title = str(row.title);
  if (title === null) {
    // An API that predates the summary: the approver sentence and the raw call.
    const subject = str(input.subject) ?? str(row.subject);
    if (subject === null) return null;
    const whatsapp = parseStagedWhatsApp(input, []);
    return {
      ...base,
      kind: "app_call",
      title: whatsapp ? visible(subject) : subject,
      app: str(input.app),
      target: null,
      changes: [],
      unchangedCount: 0,
      changesComplete: false,
      reason: null,
      consent: null,
      effects: [],
      raw: whatsapp ? visible(rawText(input.args ?? input)) : rawText(input.args ?? input),
      origin: whatsapp && origin ? { ...origin, label: visible(origin.label), via: visible(origin.via) } : origin,
      result,
      recordLink: null,
      ...(whatsapp ? { whatsapp } : {}),
      connected: null,
      customMcp: null,
      ...(canAlwaysGrant ? { canAlwaysGrant: true } : {}),
      ...(grantSuggestion ? { grantSuggestion } : {}),
    };
  }
  if (!Array.isArray(row.changes)) return null;
  const changes = row.changes.map(parseChange);
  if (changes.some((c) => c === null)) return null;
  const rawChanges = changes as StagedChange[];
  const whatsapp = parseStagedWhatsApp(input, rawChanges);
  const rawTarget = isRecord(row.target) && str(row.target.label)
    ? { kind: str(row.target.kind) ?? "record", label: str(row.target.label)!, id: str(row.target.id) }
    : null;
  const target = whatsapp && rawTarget
    ? { kind: visible(rawTarget.kind), label: visible(rawTarget.label), id: rawTarget.id ? visible(rawTarget.id) : null }
    : rawTarget;
  const effects = Array.isArray(row.effects)
    ? row.effects
        .filter((e): e is string => typeof e === "string" && e.trim() !== "")
        .map((e) => (whatsapp ? visible(e) : e))
    : [];
  const unchanged = typeof row.unchanged_count === "number" && row.unchanged_count > 0 ? Math.floor(row.unchanged_count) : 0;
  const rawReason = str(row.reason);
  const safeResult = whatsapp && result?.code !== undefined ? { ...result, code: visible(result.code) } : result;
  const reviewBlocks = parseReviewBlocks(row.review_blocks);
  return {
    ...base,
    kind: "app_call",
    title: whatsapp ? visible(title) : title,
    app: str(row.app) ?? str(input.app),
    target,
    changes: normalizeWhatsAppChanges(rawChanges, whatsapp !== null),
    unchangedCount: unchanged,
    // Only an explicit `true` makes the summary complete.
    changesComplete: row.changes_complete === true,
    reason: whatsapp && rawReason !== null ? visible(rawReason) : rawReason,
    consent: parseConsent(row.consent),
    effects,
    raw: whatsapp ? visible(rawText(row.args ?? input.args ?? input)) : rawText(row.args ?? input.args ?? input),
    origin: whatsapp && origin ? { ...origin, label: visible(origin.label), via: visible(origin.via) } : origin,
    result: safeResult,
    recordLink: str(row.record_link),
    ...(whatsapp ? { whatsapp } : {}),
    connected: null,
    customMcp: null,
    ...(reviewBlocks ? { reviewBlocks } : {}),
    ...(canAlwaysGrant ? { canAlwaysGrant: true } : {}),
    ...(grantSuggestion ? { grantSuggestion } : {}),
  };
}

function parseCreateIssue(base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : null;
  const title = input ? str(input.title)?.trim() ?? null : null;
  if (input === null || title === null) return null;
  const field = (key: string, label: string): StagedChange[] => {
    const v = str(input[key]);
    return v === null ? [] : [{ field: key, label, kind: "added", after: v }];
  };
  return {
    ...base,
    kind: "create_issue",
    title,
    app: null,
    target: null,
    changes: [
      ...field("title", "Title"),
      ...field("project", "Project"),
      ...field("priority", "Priority"),
      ...field("body", "Description"),
    ],
    unchangedCount: 0,
    changesComplete: true,
    reason: null,
    consent: null,
    effects: [],
    raw: rawText(input),
    origin: parseOrigin(row.origin),
    result,
    recordLink: null,
    connected: null,
    customMcp: null,
  };
}

/** A connected tool's staged draft or send. Any malformed part drops the row: it is never approvable. */
function parseConnectedEffect(base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : null;
  if (input === null) return null;
  const slug = str(input.slug);
  const toolkit = str(input.toolkit);
  const account = str(input.account);
  const effect = input.effect;
  if (slug === null || toolkit === null || account === null || str(input.connection_id) === null) return null;
  if (effect !== "draft" && effect !== "send") return null;
  if (typeof input.args !== "string") return null;
  let args: unknown;
  try {
    args = JSON.parse(input.args);
  } catch {
    return null;
  }
  if (!isRecord(args)) return null;
  const preview = parsePreview(input.preview);
  return {
    ...base,
    kind: "connected_effect",
    title: slug,
    app: `${account} (${toolkit})`,
    target: null,
    // Every key and value the call carries, as text: nothing is summarised away.
    changes: Object.entries(args).map(([field, v]) => ({ field, label: field, kind: "added", after: valueText(v) })),
    unchangedCount: 0,
    changesComplete: true,
    reason: null,
    consent: null,
    effects: [],
    raw: rawText(input.args),
    origin: parseOrigin(row.origin),
    result,
    recordLink: null,
    connected: { effect, slug, toolkit, account, ...(preview ? { preview } : {}) },
    customMcp: null,
  };
}

/** CAD-2556: a staged Custom MCP tool call pinned to a snapshot revision. */
function parseCustomMcpEffect(
  base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">,
  row: Record<string, unknown>,
  result: StagedResult | null,
): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : null;
  if (input === null) return null;
  const connectionId = str(input.connection_id);
  const connectionName = str(input.connection_name);
  const endpointHost = str(input.endpoint_host);
  const tool = str(input.tool);
  const snapshotRevision = input.snapshot_revision;
  if (
    connectionId === null ||
    connectionName === null ||
    endpointHost === null ||
    tool === null ||
    typeof snapshotRevision !== "number" ||
    !Number.isInteger(snapshotRevision) ||
    snapshotRevision < 1
  ) {
    return null;
  }
  if (typeof input.args !== "string") return null;
  let args: unknown;
  try {
    args = JSON.parse(input.args);
  } catch {
    return null;
  }
  if (!isRecord(args)) return null;
  const preview = parsePreview(input.preview);
  const origin = parseOrigin(row.origin);
  const activity = describeMcpActivity(endpointHost, tool, args, visible);
  const price = activity?.priceReview;
  if (price) {
    // Only trust server-side provenance and receipts, never the agent's arguments.
    const source = row.priceReviewSource;
    if (isRecord(source) && (source.mode === "refresh" || source.mode === "rollback") && typeof source.actionId === "string" && source.actionId) {
      price.source = { mode: source.mode, actionId: source.actionId };
      if (source.mode === "rollback") activity.title = "Restore previous prices";
    }
    if (typeof row.priceReviewReplacedBy === "string" && row.priceReviewReplacedBy) price.replacedBy = row.priceReviewReplacedBy;
    const receipt = isRecord(row.result) ? row.result.priceReceipt : null;
    if (base.status === "approved" && result?.ok && isRecord(receipt) &&
      typeof receipt.operationId === "string" && /^[a-f0-9-]{36}$/i.test(receipt.operationId) &&
      typeof receipt.verified === "boolean" && receipt.changedPrices === price.changes.length) {
      price.receipt = { operationId: receipt.operationId, verified: receipt.verified, changedPrices: price.changes.length };
      activity.completedLabel = receipt.verified ? "Applied and verified" : "Applied · verification mismatch";
    }
  }
  return {
    ...base,
    kind: "custom_mcp_effect",
    title: visible(tool),
    app: visible(`${connectionName} (${endpointHost})`),
    target: null,
    changes: Object.entries(args).map(([field, v]) => {
      const rendered = v !== null && typeof v === "object" ? JSON.stringify(v, null, 2) : valueText(v);
      return {
        field: visible(field),
        label: visible(field),
        kind: "added" as const,
        after: typeof rendered === "string" ? visible(rendered) : rendered,
      };
    }),
    unchangedCount: 0,
    changesComplete: true,
    reason: null,
    consent: null,
    effects: [],
    raw: visible(rawText(input.args)),
    origin: origin === null ? null : { ...origin, label: visible(origin.label), via: visible(origin.via) },
    result: result?.code === undefined ? result : { ...result, code: visible(result.code) },
    recordLink: null,
    connected: null,
    customMcp: {
      connectionId,
      connectionName: visible(connectionName),
      endpointHost: visible(endpointHost),
      tool: visible(tool),
      snapshotRevision,
      ...(preview ? { preview } : {}),
      ...(activity ? { activity } : {}),
    },
  };
}

/* `visible` is defined in ./reviewBlockModel so modules share one invisible-char guard without cycles. */

/**
 * A staged Cadence CLI write (AOS-679). `changes` is the API's full list, one
 * `added` entry per staged argument and per `set` pair; only an explicit
 * `changes_complete: true` makes it reviewable. Otherwise no summary and no
 * partial list is kept, and Approve stays off (`approvable`). A malformed row
 * (no verb, or a change that does not parse) is dropped.
 */
function parseCadenceCli(base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : {};
  const verb = str(row.verb) ?? str(input.verb);
  if (verb === null) return null;
  const complete = row.changes_complete === true;
  let changes: StagedChange[] = [];
  if (complete) {
    if (!Array.isArray(row.changes)) return null;
    const parsed = row.changes.map(parseChange);
    if (parsed.some((c) => c === null)) return null;
    changes = (parsed as StagedChange[]).map((c) => ({
      ...c,
      field: visible(c.field),
      label: visible(c.label),
      ...(typeof c.before === "string" ? { before: visible(c.before) } : {}),
      ...(typeof c.after === "string" ? { after: visible(c.after) } : {}),
    }));
  }
  const origin = parseOrigin(row.origin);
  const proposer =
    origin?.via === "home" && origin.kind === "agent" ? parseProposer(row.proposer) : null;
  const summary = complete ? str(row.summary) : null;
  const requestedBy = str(row.requested_by);
  return {
    ...base,
    proposer: proposer?.scope === "personal" ? { ...proposer, label: visible(proposer.label) } : null,
    kind: "cadence_cli",
    title: visible(str(row.title) ?? `Cadence: ${verb}`),
    app: null,
    target: null,
    changes,
    unchangedCount: 0,
    changesComplete: complete,
    reason: null,
    consent: null,
    effects: [],
    raw: visible(rawText(typeof row.args === "string" ? row.args : (input.args ?? ""))),
    origin: origin === null ? null : { ...origin, label: visible(origin.label), via: visible(origin.via) },
    result: result?.code === undefined ? result : { ...result, code: visible(result.code) },
    recordLink: null,
    cli: { verb: visible(verb), summary: summary === null ? null : visible(summary), requestedBy: requestedBy === null ? null : visible(requestedBy) },
    connected: null,
    customMcp: null,
  };
}

/** AOS-711: a member's request for an owner-only report. A row whose input is not the contract's is dropped. */
function parseShareRequest(base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
  const share = parseShareInput(row.input);
  if (share === null) return null;
  const approvedBy = isRecord(row.approvedBy) ? str(row.approvedBy.label) : null;
  return {
    ...base,
    proposer: null,
    kind: "share_request",
    title: `${share.requester} · ${share.viewLabel}`,
    app: share.appLabel,
    target: null,
    changes: [],
    unchangedCount: 0,
    changesComplete: true,
    reason: share.reason ?? null,
    consent: null,
    effects: [],
    raw: rawText(row.input),
    origin: null,
    result,
    recordLink: null,
    connected: null,
    customMcp: null,
    share,
    decidedBy: approvedBy,
  };
}

function parseAccessRequest(base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
  const access = parseAccessInput(row.input);
  if (access === null) return null;
  const approvedBy = isRecord(row.approvedBy) ? str(row.approvedBy.label) : null;
  return {
    ...base,
    proposer: null,
    kind: "access_request",
    title: `${access.requester} · ${access.targetLabel}`,
    app: access.kind === "project" ? "Project access" : "Wiki access",
    target: null,
    changes: [],
    unchangedCount: 0,
    changesComplete: true,
    reason: access.reason ?? null,
    consent: null,
    effects: [],
    raw: rawText(row.input),
    origin: null,
    result,
    recordLink: null,
    connected: null,
    customMcp: null,
    access,
    decidedBy: approvedBy,
  };
}

function parseActionBatch(
  base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">,
  row: Record<string, unknown>,
  result: StagedResult | null,
): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : {};
  const resultBatch = isRecord(row.result) && isRecord(row.result.batch) ? row.result.batch : undefined;
  const batch = parseBatchSummary(row.batch, base.id, base.createdAt, base.status, input, resultBatch);
  if (batch === null) return null;
  const origin = parseOrigin(row.origin);
  return {
    ...base,
    kind: "action_batch",
    title: visible(batch.title),
    app: "Batch",
    target: { kind: "batch", label: `${batch.totalCount} items`, id: batch.batchKey },
    changes: [],
    unchangedCount: 0,
    changesComplete: true,
    reason: batch.summary ? visible(batch.summary) : null,
    consent: null,
    effects: [],
    raw: visible(rawText(row.batch ?? row.input)),
    origin: origin === null ? null : { ...origin, label: visible(origin.label), via: visible(origin.via) },
    result,
    decisionReason: base.decisionReason ?? batch.decisionReason,
    recordLink: null,
    connected: null,
    customMcp: null,
    batch,
  };
}

function parseReminder(base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">, row: Record<string, unknown>, result: StagedResult | null): StagedWrite {
  const input = isRecord(row.input) ? row.input : {};
  const changes = Array.isArray(row.changes) ? row.changes.map(parseChange).filter((c): c is StagedChange => c !== null) : [];
  const value = (key: string): unknown => input[key] ?? changes.find((c) => c.field === key)?.after;
  const text = str(value("text"));
  const timezone = str(value("timezone"));
  const at = str(value("at"));
  const weekday = value("weekday");
  const hour = value("hour");
  const minute = value("minute");
  const integer = (v: unknown, max: number): number | null => {
    if (typeof v !== "number" && (typeof v !== "string" || !/^\d+$/.test(v))) return null;
    const n = Number(v);
    return Number.isInteger(n) && n >= 0 && n <= max ? n : null;
  };
  const day = integer(weekday, 6), h = integer(hour, 23), m = integer(minute, 59);
  const when = Object.prototype.hasOwnProperty.call(input, "when") ? input.when : value("when");
  const hasWhen = Object.prototype.hasOwnProperty.call(input, "when") || Object.prototype.hasOwnProperty.call(input, "already_at_target") || changes.some((c) => c.field === "when");
  const event = isRecord(when) && when.kind === "ticket_status" && str(when.issueId)
    && typeof when.toStatus === "string" && ["backlog", "ready", "doing", "review", "done", "dropped"].includes(when.toStatus)
    && typeof input.already_at_target === "boolean";
  const reminder: ReminderInput | undefined = hasWhen
    ? text && event && isRecord(when) ? { text, when: { kind: "ticket_status", issueId: when.issueId as string, toStatus: when.toStatus as string }, already_at_target: input.already_at_target as boolean } : undefined
    : text && timezone
      ? at ? { text, timezone, at } : day !== null && h !== null && m !== null ? { text, timezone, weekday: day, hour: h, minute: m } : undefined
      : undefined;
  return {
    ...base, kind: "reminder_propose", title: visible(str(row.title) ?? "Private reminder"),
    app: null, target: null, changes, unchangedCount: 0, changesComplete: !!reminder,
    reason: null, consent: null, effects: [], raw: visible(rawText(row.input)),
    origin: parseOrigin(row.origin), result, recordLink: null, connected: null, reminder,
  };
}

function strList(v: unknown): string[] {
  if (!Array.isArray(v)) return [];
  const out: string[] = [];
  for (const item of v) {
    const s = str(item);
    if (s !== null) out.push(visible(s.trim()));
  }
  return out;
}

function parseAgentProfileCreateProposal(input: Record<string, unknown>, rowReason: string | null): AgentProfileCreateProposal | null {
  const rawAlias = str(input.alias) ?? str(input.name);
  if (rawAlias === null) return null;
  const alias = visible(rawAlias.trim().replace(/^@+/, "")) || visible(rawAlias.trim());
  const rawName = str(input.name);
  const name = rawName ? visible(rawName.trim()) : null;
  const rawCatalogue = str(input.catalogue);
  const catalogue = rawCatalogue ? visible(rawCatalogue.trim()) : null;
  const rawRole = str(input.role) ?? str(input.team_role);
  const role = rawRole ? visible(rawRole.trim()) : null;
  const rawProject = str(input.default_project);
  const defaultProject = rawProject ? visible(rawProject.trim()) : null;
  const allowedApps = strList(input.allowed_apps);
  const allowedCallers = strList(input.allowed_callers);
  const skills = strList(input.skills);
  const enabledTools = strList(input.enabled_tools);
  const appLinks: string[] = [];
  if (Array.isArray(input.app_links)) {
    for (const item of input.app_links) {
      if (typeof item === "string") {
        const s = str(item);
        if (s) appLinks.push(visible(s.trim()));
      } else if (isRecord(item)) {
        const key = str(item.app_key) ?? str(item.app) ?? str(item.key) ?? str(item.name);
        const access = str(item.access);
        if (key) appLinks.push(visible(access ? `${key.trim()} (${access.trim()})` : key.trim()));
      }
    }
  }
  const approveSkillDrafts: AgentProfileCreateSkillDraftPin[] = [];
  if (Array.isArray(input.approve_skill_drafts)) {
    for (const item of input.approve_skill_drafts) {
      if (typeof item === "string") {
        const s = str(item);
        if (s) approveSkillDrafts.push({ name: visible(s.trim()), revision: null, digest: null });
      } else if (isRecord(item)) {
        const skillName = str(item.name);
        if (!skillName) continue;
        const rev = typeof item.revision === "number" && Number.isInteger(item.revision) && item.revision >= 1 ? item.revision : null;
        const digest = str(item.digest);
        approveSkillDrafts.push({
          name: visible(skillName.trim()),
          revision: rev,
          digest: digest ? visible(digest.trim()) : null,
        });
      }
    }
  }
  const knowledgeFiles: AgentProfileCreateKnowledgeFile[] = [];
  if (Array.isArray(input.knowledge_files)) {
    for (const item of input.knowledge_files) {
      if (typeof item === "string") {
        const s = str(item);
        if (s) knowledgeFiles.push({ path: visible(s.trim()), summary: null });
      } else if (isRecord(item)) {
        const path = str(item.filename) ?? str(item.path) ?? str(item.name) ?? str(item.title);
        if (!path) continue;
        const content = str(item.summary) ?? str(item.description);
        knowledgeFiles.push({
          path: visible(path.trim()),
          summary: content ? visible(content.trim()) : null,
        });
      }
    }
  }
  const rawResponsibilities = str(input.responsibilities) ?? str(input.job);
  const responsibilities = rawResponsibilities ? visible(rawResponsibilities) : null;
  const rawModel = str(input.model);
  const model = rawModel ? visible(rawModel.trim()) : null;
  const rawReason = rowReason ?? str(input.reason);
  const reason = rawReason ? visible(rawReason.trim()) : null;
  return {
    alias,
    name,
    catalogue,
    role,
    defaultProject,
    allowedApps,
    allowedCallers,
    skills,
    approveSkillDrafts,
    knowledgeFiles,
    enabledTools,
    appLinks,
    responsibilities,
    model,
    reason,
  };
}

function parseAgentProfileProposeCreate(
  base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">,
  row: Record<string, unknown>,
  result: StagedResult | null,
): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : null;
  if (input === null) return null;
  const proposal = parseAgentProfileCreateProposal(input, str(row.reason));
  if (proposal === null) return null;
  const complete = row.changes_complete !== false;
  let changes: StagedChange[] = [];
  if (Array.isArray(row.changes)) {
    const parsed = row.changes.map(parseChange);
    if (parsed.some((c) => c === null)) return null;
    changes = (parsed as StagedChange[]).map((c) => ({
      ...c,
      field: visible(c.field),
      label: visible(c.label),
      ...(typeof c.before === "string" ? { before: visible(c.before) } : {}),
      ...(typeof c.after === "string" ? { after: visible(c.after) } : {}),
    }));
  } else {
    const add = (field: string, label: string, after: string | null | undefined) => {
      if (after !== undefined && after !== null && after !== "") {
        changes.push({ field, label, kind: "added", after });
      }
    };
    add("alias", "Alias", `@${proposal.alias}`);
    add("name", "Name", proposal.name);
    add("catalogue", "Catalogue", proposal.catalogue ?? "custom");
    add("default_project", "Default project", proposal.defaultProject);
    if (proposal.allowedApps.length > 0) add("allowed_apps", "Allowed apps", proposal.allowedApps.join(", "));
    if (proposal.appLinks.length > 0) add("app_links", "App links", proposal.appLinks.join(", "));
    if (proposal.allowedCallers.length > 0) add("allowed_callers", "Allowed callers", proposal.allowedCallers.join(", "));
    if (proposal.knowledgeFiles.length > 0) {
      add("knowledge_files", "Knowledge files", proposal.knowledgeFiles.map((f) => f.path).join(", "));
    }
    if (proposal.skills.length > 0) add("skills", "Skills", proposal.skills.join(", "));
    if (proposal.enabledTools.length > 0) add("enabled_tools", "Enabled opt-in tools", proposal.enabledTools.join(", "));
    add("responsibilities", "Instructions", proposal.responsibilities);
  }
  const origin = parseOrigin(row.origin);
  const defaultTitle =
    proposal.name && proposal.name.toLowerCase() !== proposal.alias.toLowerCase()
      ? `Create agent: ${proposal.name} (@${proposal.alias})`
      : `Create agent: @${proposal.alias}`;
  return {
    ...base,
    kind: "agent_profile_propose_create",
    title: visible(str(row.title) ?? defaultTitle),
    app: "Agents",
    target: { kind: "agent_profile", label: `@${proposal.alias}`, id: null },
    changes,
    unchangedCount: 0,
    changesComplete: complete,
    reason: proposal.reason,
    consent: null,
    effects: [],
    raw: visible(rawText(input)),
    origin: origin === null ? null : { ...origin, label: visible(origin.label), via: visible(origin.via) },
    result,
    recordLink: null,
    connected: null,
    customMcp: null,
    agentProfileCreate: proposal,
  };
}

/** AOS-906: owner-staged CAS Markdown knowledge write for an active agent profile. */
function parseAgentKnowledgeProposeWrite(
  base: Pick<StagedWrite, "id" | "status" | "createdAt" | "decidedAt" | "decisionReason" | "proposer">,
  row: Record<string, unknown>,
  result: StagedResult | null,
): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : null;
  if (input === null) return null;
  const profileId = str(input.profile_id);
  const filename = str(input.filename);
  if (profileId === null || filename === null) return null;
  const profileName = str(input.profile_name) ?? profileId;
  const complete = row.changes_complete === true;
  let changes: StagedChange[] = [];
  if (complete) {
    if (!Array.isArray(row.changes)) return null;
    const parsed = row.changes.map(parseChange);
    if (parsed.some((c) => c === null)) return null;
    changes = (parsed as StagedChange[]).map((c) => ({
      ...c,
      field: visible(c.field),
      label: visible(c.label),
      ...(typeof c.before === "string" ? { before: visible(c.before) } : {}),
      ...(typeof c.after === "string" ? { after: visible(c.after) } : {}),
    }));
  }
  const rawReason = str(row.reason) ?? str(input.reason);
  const origin = parseOrigin(row.origin);
  return {
    ...base,
    proposer: base.proposer ? { ...base.proposer, label: visible(base.proposer.label) } : null,
    kind: "agent_knowledge_propose_write",
    title: visible(str(row.title) ?? `Update knowledge: @${profileName}/${filename}`),
    app: "Agents",
    target: {
      kind: "agent_knowledge",
      label: visible(`@${profileName}/${filename}`),
      id: visible(profileId),
    },
    changes,
    unchangedCount: 0,
    changesComplete: complete,
    reason: rawReason === null ? null : visible(rawReason),
    consent: null,
    effects: [],
    raw: visible(rawText(input)),
    origin: origin === null ? null : { ...origin, label: visible(origin.label), via: visible(origin.via) },
    result: result?.code === undefined ? result : { ...result, code: visible(result.code) },
    recordLink: null,
    connected: null,
    customMcp: null,
  };
}

/** Approve is offered only for a row whose whole request can be read. Deny is always safe. */
export function approvable(write: StagedWrite): boolean {
  const prices = write.customMcp?.activity?.priceReview;
  if (prices !== undefined) return prices !== null && !prices.replacedBy && write.result?.code !== "expired" && prices.expiresAt * 1000 > Date.now();
  return write.changesComplete || (write.kind !== "cadence_cli" &&
    write.kind !== "reminder_propose" &&
    write.kind !== "agent_profile_propose_create" &&
    write.kind !== "agent_knowledge_propose_write");
}

/** One list row → a decision, or null when it is not one we can show. */
export function parseStagedRow(row: unknown): StagedWrite | null {
  if (!isRecord(row)) return null;
  const id = str(row.id);
  const status = row.status;
  if (id === null || typeof status !== "string" || !STATUSES.includes(status)) return null;
  if (typeof row.createdAt !== "number" || !Number.isFinite(row.createdAt)) return null;
  const result = parseResult(row.result);
  if (result === "invalid") return null;
  const base = {
    id,
    status: status as StagedStatus,
    createdAt: row.createdAt,
    externalApprovalReceipts: row.externalApprovalReceipts === true,
    decidedAt: typeof row.decidedAt === "number" && Number.isFinite(row.decidedAt) ? row.decidedAt : null,
    // The share-request fixture names it `decisionReason`; the other tools `decision_reason`.
    decisionReason: str(row.decision_reason) ?? str(row.decisionReason),
    // An explicit origin identifies the original CLI/MCP actor, not the assistant.
    proposer: row.origin == null ? parseProposer(row.proposer) : null,
    ...(isRecord(row.source) && row.source.kind === "endpoint_delivery" &&
      typeof row.source.endpoint_id === "string" && row.source.endpoint_id &&
      typeof row.source.delivery_id === "string" && row.source.delivery_id
      ? { source: { kind: "endpoint_delivery" as const, endpoint_id: row.source.endpoint_id, delivery_id: row.source.delivery_id } }
      : {}),
  };
  if (row.tool === "app_call") return parseAppCall(base, row, result);
  if (row.tool === "board_create_issue") return parseCreateIssue(base, row, result);
  if (row.tool === "connected_effect") return parseConnectedEffect(base, row, result);
  if (row.tool === "custom_mcp_effect") return parseCustomMcpEffect(base, row, result);
  if (row.tool === "cadence_cli") return parseCadenceCli(base, row, result);
  if (row.tool === "share_request") return parseShareRequest(base, row, result);
  if (row.tool === "access_request") return parseAccessRequest(base, row, result);
  if (row.tool === "reminder_propose") return parseReminder(base, row, result);
  if (row.tool === "agent_profile_propose_create") return parseAgentProfileProposeCreate(base, row, result);
  if (row.tool === "agent_knowledge_propose_write") return parseAgentKnowledgeProposeWrite(base, row, result);
  if (row.tool === "action_batch") return parseActionBatch(base, row, result);
  return null;
}

export function parseStagedList(body: unknown): StagedWrite[] | null {
  if (!isRecord(body) || !Array.isArray(body.actions)) return null;
  return body.actions.map(parseStagedRow).filter((r): r is StagedWrite => r !== null);
}

export function isExternalToolDecision(write: Pick<StagedWrite, "kind">): boolean {
  return write.kind === "connected_effect" || write.kind === "custom_mcp_effect";
}

/** Pending external requests that cannot be decided through the current receipt API. */
export function isLegacyExternalRequest(write: StagedWrite, receiptsSupported: boolean): boolean {
  return write.status === "pending" && isExternalToolDecision(write) && (!receiptsSupported || write.externalApprovalReceipts !== true);
}

/** Home's waiting badges omit pending requests that cannot be decided. */
export function countNonLegacyRequests(rows: readonly StagedWrite[], receiptsSupported: boolean): number {
  let count = 0;
  for (const write of rows) {
    if (!isLegacyExternalRequest(write, receiptsSupported)) count++;
  }
  return count;
}

/** The origin shown before a tool decision, not the tool's argument summary. */
export function externalToolDestination(write: StagedWrite): string | null {
  return write.customMcp?.endpointHost ?? write.connected?.account ?? null;
}

/** The provider may have acted: not a failure, not a success, and not "nothing ran", whatever the row's status. */
export const isUncertain = (write: StagedWrite): boolean =>
  (isExternalToolDecision(write) || write.whatsapp != null) &&
  write.result?.ok === false &&
  (write.result.code === "uncertain" || write.result.code === "decision_submission_unconfirmed" || write.result.retry === true);

export function hasPendingExternalUncertainty(write: StagedWrite): boolean {
  return write.status === "pending" && isExternalToolDecision(write) && isUncertain(write);
}

export function outcomeOf(write: StagedWrite): StagedOutcome {
  if (write.kind === "action_batch") {
    if (!write.batch) return "unconfirmed";
    if (write.batch.status === "pending" || write.batch.status === "running") return "pending";
    if (write.batch.status === "denied") return "denied";
    if (write.batch.status === "completed") return "applied";
    return "failed";
  }
  if (write.status === "pending") return "pending";
  if (isUncertain(write)) return "unconfirmed";
  if (write.status === "denied") return "denied";
  if (write.result?.ok === false) return "failed";
  if (write.kind === "custom_mcp_effect" && write.externalApprovalReceipts !== true) return "unconfirmed";
  // Success is only ever what the row says: ok === true (or the ticket a create made).
  if (write.result?.ok === true || (write.kind === "create_issue" && write.result?.ticket)) return "applied";
  return "unconfirmed";
}

export function priceStatus(write: StagedWrite, t: (s: string) => string, checking = false): string {
  const activity = write.customMcp?.activity;
  const price = activity?.priceReview;
  const outcome = outcomeOf(write);
  if (checking || isUncertain(write) || outcome === "unconfirmed") return t("Decision not confirmed");
  if (outcome === "applied") return t(activity?.completedLabel ?? "Prices updated");
  if (outcome === "failed") return t("Did not apply");
  if (outcome === "denied") return t("Rejected");
  if (price?.replacedBy) return t("Preview replaced");
  if (!price) return t("Incomplete price review");
  return t(approvable(write) ? "Needs approval" : "Preview expired");
}

type ToolReceipt = {
  decision: "Approval recorded" | "Denial recorded" | null;
  execution: "Applied" | "Sent" | "Drafted" | "Did not apply" | "Tool execution unconfirmed" | null;
};

/** Labels for the decision and the separate provider result of an external tool. */
export function externalToolReceipt(write: StagedWrite): ToolReceipt {
  if (write.status !== "approved") {
    return {
      decision: write.status === "denied" ? "Denial recorded" : null,
      execution: isUncertain(write) ? "Tool execution unconfirmed" : null,
    };
  }

  const outcome = outcomeOf(write);
  const execution = outcome === "applied"
    ? write.connected === null ? "Applied" : write.connected.effect === "send" ? "Sent" : "Drafted"
    : outcome === "failed" ? "Did not apply" : "Tool execution unconfirmed";
  return { decision: "Approval recorded", execution };
}

/** Plain reasons for the closed set of apply codes; anything else says so. */
const REASONS: Readonly<Record<string, string>> = {
  record_not_found: "the record no longer exists",
  revision_conflict: "the record changed after it was staged",
  record_exists: "a record with that id already exists",
  record_too_large: "the record would be too large",
  validation_failed: "the app rejected a value",
  invalid: "the app rejected the request",
  owner_required: "only the workspace owner can run this",
  screen_access_denied: "the app's connection lacks permission",
  operation_not_declared: "the app does not offer this operation",
  app_unavailable: "the app could not be reached",
  storage_unavailable: "the record store could not be reached",
  refused: "the app refused it",
};

const CONNECTED_REASONS: Readonly<Record<string, string>> = {
  expired: "it was staged more than 7 days ago and has expired",
  owner_required: "only the workspace owner can run this",
  invalid: "the request was not valid",
  unavailable: "the tool is no longer published or priced",
  not_allowlisted: "the tool is not on the allowed list",
  toolkit_disabled: "this kind of connection is turned off",
  foreign_connection: "the connection belongs to someone else",
  connection_inactive: "the connection is no longer active",
  connection_access_denied: "the connection does not allow this",
  insufficient_funds: "there are not enough funds to run it",
  invalid_provider_response: "the provider's reply could not be understood",
  upstream_error: "the provider reported an error",
};

const CUSTOM_MCP_REASONS: Readonly<Record<string, string>> = {
  expired: "it was staged more than 7 days ago and has expired",
  owner_required: "only the workspace owner can run this",
  invalid: "the request was not valid",
  snapshot_drift: "the Custom MCP tool definition changed since it was staged",
  stale_revision: "the Custom MCP tool definition changed since it was staged",
  drift_review_required: "the Custom MCP server has pending changes that must be reviewed first",
  auth_expired: "authorization for this Custom MCP server expired — reconnect in Settings → Connections",
  tool_disabled: "this Custom MCP tool is disabled",
  connection_access_denied: "this Custom MCP server policy does not allow this action",
  ssrf_blocked: "the remote endpoint host is blocked",
  ssrf_redirect_blocked: "the remote server attempted a blocked redirect",
  mcp_upstream_error: "the remote Custom MCP server reported an error",
  upstream_error: "the remote Custom MCP server reported an error",
  timeout: "the remote Custom MCP server timed out",
};

export function failureReason(write: StagedWrite): string {
  if (write.kind === "action_batch" && write.batch) {
    return write.batch.lastError ?? `${write.batch.failedCount || "some"} batch items failed`;
  }
  if (isExternalToolDecision(write) && isUncertain(write)) return "the provider may have acted, so do not assume it did not";
  const code = write.result?.code;
  if (write.kind === "reminder_propose") {
    switch (code) {
      case "owner_required":
      case "approval_authority_changed": return "your access to this private chat changed";
      case "destination_missing":
      case "not_found": return "this private chat is no longer available";
      case "source_unavailable": return "the watched ticket is no longer available";
      case "validation_failed": return "the reminder time is no longer valid";
      default: return "the reminder was not scheduled";
    }
  }
  if (write.kind === "agent_knowledge_propose_write") {
    switch (code) {
      case "not_found": return "the agent profile is no longer active";
      case "capability_unavailable": return "knowledge storage is not available";
      case "revision_conflict": return "the knowledge file changed after it was staged";
      default: return (code && REASONS[code]) || "the reason is not recognised";
    }
  }
  if (write.cli) return `refused (${code ?? "unknown"})`;
  if (write.customMcp != null) return (code && CUSTOM_MCP_REASONS[code]) || `refused (${code ?? "unknown"})`;
  if (write.connected !== null) return (code && CONNECTED_REASONS[code]) || `refused (${code ?? "unknown"})`;
  if (write.whatsapp != null) return (code && REASONS[code]) || `refused (${code ?? "unknown"})`;
  return (code && REASONS[code]) || "the reason is not recognised";
}

/** A failure reason in the viewer's language; an unlisted connected code keeps its code, as data. */
export function reasonText(reason: string, t: (english: string) => string): string {
  const code = /^refused \((.*)\)$/s.exec(reason)?.[1];
  return code === undefined ? t(reason) : t("refused ({code})").replace("{code}", () => isolate(code));
}

/** "Jamie asks for Profit and loss · 1 Jul – 30 Sep 2026 · Prior year": who, what, and the view's options in words. */
export function shareHeadline(share: Pick<ShareInput, "requester" | "viewLabel" | "params">, t: (english: string) => string): string {
  // `optionsLine` only needs to know whether dates read in Chinese; the catalogue answers that.
  const locale = t("Prior year") === "Prior year" ? "en" : "zh-TW";
  const head = t("{name} asks for {view}").replace("{name}", () => share.requester).replace("{view}", () => share.viewLabel);
  const period = optionsLine(share.params, locale, t);
  return period === "" ? head : `${head} · ${period}`;
}

function localizedAppCallTitle(title: string, t: (english: string) => string): string {
  if (title === "Add 1 record together") return t("Add 1 record together");
  const batchMatch = /^Add (\d+) records together$/.exec(title);
  if (batchMatch) return t("Add {n} records together").replace("{n}", batchMatch[1]);
  if (title === "Add a record") return t("Add a record");
  const tableMatch = /^Add a record to (.+)$/.exec(title);
  if (tableMatch) return t("Add a record to {table}").replace("{table}", () => tableMatch[1]);
  return title;
}

/** The row's own heading: a connected effect leads with its verb. */
export function titleOf(write: StagedWrite, t: (english: string) => string): string {
  if (write.kind === "reminder_propose") return t("Schedule reminder");
  if (write.share) return shareHeadline(write.share, t);
  if (write.access) {
    return t("{name} asks for {target}")
      .replace("{name}", () => write.access!.requester)
      .replace("{target}", () => write.access!.targetLabel);
  }
  if (write.customMcp != null) return `${t("Run tool")} · ${write.title}`;
  if (write.kind === "app_call") return localizedAppCallTitle(write.title, t);
  return write.connected === null ? write.title : `${t(write.connected.effect === "send" ? "Send" : "Draft")} · ${write.title}`;
}

type Say = (english: string) => string;
const same: Say = (s) => s;

/** External attribution is kept by the parser; a verified assistant label wins over a Home fallback. */
export function askedBy(write: StagedWrite, t: Say = same): string | null {
  if (write.share) return write.share.requester;
  if (write.access) return write.access.requesterHandle ? `${write.access.requester} (${write.access.requesterHandle})` : write.access.requester;
  if (write.proposer) {
    const { label, scope } = write.proposer;
    return `${label} · ${t(scope === "workspace" ? "Workspace assistant" : "Personal assistant")}`;
  }
  if (write.cli) return write.cli.requestedBy ?? (write.origin?.label ?? null);
  const o = write.origin;
  if (o === null) return null;
  return `${o.label} (${o.kind === "agent" || o.kind === "person" ? t(o.kind) : o.kind})`;
}

/** The rail's second line: `CRM · Atlas (agent)`. */
export function sourceLine(write: StagedWrite, t: Say = same): string {
  return [write.app, askedBy(write, t)].filter((p): p is string => !!p).join(" · ");
}

/** `just now`, `4 min`, `2 h`, `3 d` since `fromMs`, in the viewer's language. */
export function ageText(fromMs: number, t: Say = same, nowMs = Date.now()): string {
  const s = Math.max(0, Math.floor((nowMs - fromMs) / 1000));
  if (s < 60) return t("just now");
  if (s < 3600) return t("{n} min").replace("{n}", String(Math.floor(s / 60)));
  if (s < 86400) return t("{n} h").replace("{n}", String(Math.floor(s / 3600)));
  return t("{n} d").replace("{n}", String(Math.floor(s / 86400)));
}

export function auditTime(ms: number, t: Say): string {
  const exact = Math.abs(ms) <= 8.64e15 ? new Date(ms).toISOString() : "—";
  return `${ageText(ms, t)} (${exact})`;
}

/** The keys the call itself sent (`profile` in the stored args), or null when they cannot be read. */
export function sentFields(write: StagedWrite): Set<string> | null {
  if (write.kind !== "app_call") return null;
  try {
    const call: unknown = JSON.parse(write.raw);
    const profile = isRecord(call) ? call.profile : null;
    return isRecord(profile) ? new Set(Object.keys(profile)) : null;
  } catch {
    return null;
  }
}

/** Isolate initiators and terminators inside shown text could close the isolate around it. */
export const isolate = (text: string): string => text.replace(/[\u2066-\u2069]/g, "");

export type StagedDomain = "marketing" | "design" | "business" | "operations" | "engineering" | "workspace";

function matchDomainText(text: string): StagedDomain | null {
  const s = text.toLowerCase();
  if (/\b(marketing|campaign|newsletter|mailchimp|resend|promo|seo|social|ad|ads|audience)\b/.test(s)) return "marketing";
  if (/\b(design|figma|brand|creative|mockup|asset|palette|typography|ui|ux)\b/.test(s)) return "design";
  if (/\b(crm|customer|contact|deal|lead|quote|invoice|billing|stripe|shopify|sales|account|revenue)\b/.test(s)) return "business";
  if (/\b(ops|operation|operations|incident|vendor|inventory|support|runbook|compliance|procurement|schedule)\b/.test(s)) return "operations";
  if (/\b(git|github|repo|pull request|deploy|release|ci|api|worker|code|engineering)\b/.test(s)) return "engineering";
  return null;
}

/** Classify a staged write by its domain surface for consistent cross-domain presentation. */
export function stagedDomain(write: StagedWrite): StagedDomain {
  if (write.kind === "agent_profile_propose_create" || write.kind === "agent_knowledge_propose_write") return "workspace";
  if (write.kind === "create_issue") {
    const project = write.changes.find((c) => c.field === "project")?.after ?? "";
    return (
      matchDomainText(project) ??
      matchDomainText([write.title, ...write.changes.map((c) => `${c.field} ${c.after ?? ""}`)].join(" ")) ??
      "workspace"
    );
  }
  return matchDomainText([write.app ?? "", write.target?.kind ?? ""].join(" ")) ?? matchDomainText(write.title) ?? "workspace";
}

const DOMAIN_LABELS: Readonly<Record<StagedDomain, string>> = {
  marketing: "Marketing",
  design: "Design",
  business: "Business",
  operations: "Operations",
  engineering: "Engineering",
  workspace: "Workspace",
};

export const stagedDomainLabel = (domain: StagedDomain): string => DOMAIN_LABELS[domain];

/** CAD-3115: extract before/after text when an `agent_knowledge_propose_write` row updates an existing file. */
export function knowledgeConflictChange(
  write: StagedWrite,
): { filename: string; before: string; after: string } | null {
  if (write.kind !== "agent_knowledge_propose_write" || !write.changesComplete) return null;
  const change = write.changes.find(
    (item) =>
      item.field === "knowledge" &&
      item.kind === "changed" &&
      typeof item.before === "string" &&
      typeof item.after === "string",
  );
  if (!change || typeof change.before !== "string" || typeof change.after !== "string") return null;
  return {
    filename: change.label,
    before: change.before,
    after: change.after,
  };
}
