/**
 * Pure presentation, outcome, receipt, domain, and time helpers for staged writes.
 */

import { optionsLine } from "../canvas/viewParams";
import type { ShareInput } from "../home/shareRequest";
import type { StagedDomain, StagedOutcome, StagedWrite, ToolReceipt } from "./stagedWriteTypes";

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** Approve is offered only for a row whose whole request can be read. Deny is always safe. */
export function approvable(write: StagedWrite): boolean {
  const prices = write.customMcp?.activity?.priceReview;
  if (prices !== undefined) return prices !== null && !prices.replacedBy && write.result?.code !== "expired" && prices.expiresAt * 1000 > Date.now();
  return write.changesComplete || (write.kind !== "cadence_cli" &&
    write.kind !== "reminder_propose" &&
    write.kind !== "agent_profile_propose_create" &&
    write.kind !== "agent_knowledge_propose_write");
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
