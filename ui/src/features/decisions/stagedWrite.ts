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

import { parseAccessInput } from "../home/accessRequest";
import { parseShareInput } from "../home/shareRequest";
import { parseBatchSummary } from "./actionBatch";
import { describeMcpActivity } from "./mcpActivity";
import { parseReviewBlocks, visible, type ReviewBlock } from "./reviewBlockModel";
import {
  parseAgentKnowledgeProposeWrite,
  parseAgentProfileProposeCreate,
} from "./stagedWriteAgentParsers";
import {
  isRecord,
  parseChange,
  parseConsent,
  parseGrantSuggestion,
  parseOrigin,
  parsePreview,
  parseProposer,
  parseResult,
  rawText,
  str,
  valueText,
  type StagedWriteBase,
} from "./stagedWritePrimitives";
import type {
  ReminderInput,
  StagedChange,
  StagedResult,
  StagedStatus,
  StagedWhatsApp,
  StagedWrite,
} from "./stagedWriteTypes";

export { visible, type ReviewBlock };
export type {
  AgentProfileCreateKnowledgeFile,
  AgentProfileCreateProposal,
  AgentProfileCreateSkillDraftPin,
  ConnectedPreview,
  GrantSuggestion,
  ReminderInput,
  StagedChange,
  StagedDomain,
  StagedOrigin,
  StagedOutcome,
  StagedProposer,
  StagedResult,
  StagedStatus,
  StagedWhatsApp,
  StagedWrite,
  ToolReceipt,
} from "./stagedWriteTypes";
export {
  ageText,
  approvable,
  askedBy,
  auditTime,
  countNonLegacyRequests,
  externalToolDestination,
  externalToolReceipt,
  failureReason,
  hasPendingExternalUncertainty,
  isExternalToolDecision,
  isLegacyExternalRequest,
  isUncertain,
  isolate,
  knowledgeConflictChange,
  outcomeOf,
  priceStatus,
  reasonText,
  sentFields,
  shareHeadline,
  sourceLine,
  stagedDomain,
  stagedDomainLabel,
  titleOf,
} from "./stagedWritePresentation";

export { parsePreview, rawText, valueText } from "./stagedWritePrimitives";

const STATUSES: readonly string[] = ["pending", "approved", "denied"];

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

function parseAppCall(base: StagedWriteBase, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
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

function parseCreateIssue(base: StagedWriteBase, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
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
function parseConnectedEffect(base: StagedWriteBase, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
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
  base: StagedWriteBase,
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
function parseCadenceCli(base: StagedWriteBase, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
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
function parseShareRequest(base: StagedWriteBase, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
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

function parseAccessRequest(base: StagedWriteBase, row: Record<string, unknown>, result: StagedResult | null): StagedWrite | null {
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
  base: StagedWriteBase,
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

function parseReminder(base: StagedWriteBase, row: Record<string, unknown>, result: StagedResult | null): StagedWrite {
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
