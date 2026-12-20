/**
 * Core domain types for staged owner decisions (`GET /api/assist/actions`).
 * Shared by `stagedWrite.ts` (parsers) and `stagedWritePresentation.ts` (display helpers).
 */

import type { AccessInput } from "../home/accessRequest";
import type { ShareInput } from "../home/shareRequest";
import type { StagedBatch } from "./actionBatch";
import type { McpActivity } from "./mcpActivity";
import type { ReviewBlock } from "./reviewBlockModel";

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

export type StagedDomain = "marketing" | "design" | "business" | "operations" | "engineering" | "workspace";

export type ToolReceipt = {
  decision: "Approval recorded" | "Denial recorded" | null;
  execution: "Applied" | "Sent" | "Drafted" | "Did not apply" | "Tool execution unconfirmed" | null;
};
