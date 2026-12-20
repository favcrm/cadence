import { ApiError } from "../../../lib/api";
import {
  RECORD_CALL_VERBS,
  RECORD_SLOT_VERBS,
  type ActionArgs,
  type ActionRefusal,
  type ActionResult,
  type RecordCallVerb,
  type RecordSlotVerb,
} from "./screenProtocol";

export type LinkedMediaKind = "image" | "video" | "audio" | "document";
export type LinkedStagedAttachment = {
  attachment_id: string;
  kind: LinkedMediaKind;
  mime_type: string;
  file_name: string | null;
  byte_length: number;
  sha256: string;
  expires_at: string;
};
export type WhatsAppMediaDownloadResult =
  | { ok: true; bytes: ArrayBuffer; mimeType: string; fileName: string | null; sha256: string }
  | { ok: false; refusal: ActionRefusal };

export const ATTACHMENT_ID_RE = /^wam_[0-9a-f]{32}$/;
export const SHA256_HEX_RE = /^[0-9a-f]{64}$/;
export const LINKED_MEDIA_KINDS = new Set<string>(["image", "video", "audio", "document"]);
const SAFE_LINKED_MEDIA_MIMES = new Set<string>([
  "image/jpeg",
  "image/png",
  "image/webp",
  "video/mp4",
  "video/webm",
  "video/3gpp",
  "video/quicktime",
  "audio/mpeg",
  "audio/ogg",
  "audio/mp4",
  "audio/aac",
  "audio/wav",
  "audio/webm",
  "application/pdf",
  "text/plain",
  "text/csv",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  "application/vnd.openxmlformats-officedocument.presentationml.presentation",
]);

export const SAFE_MEDIA_ARTIFACT_MIMES = new Set<string>([
  "video/mp4",
  "video/webm",
  "image/png",
  "image/jpeg",
  "image/webp",
]);

export function normalizedSafeMime(raw: string | null, allowlist: ReadonlySet<string> = SAFE_LINKED_MEDIA_MIMES): string | null {
  const base = (raw ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  return allowlist.has(base) ? base : null;
}

export async function sha256Hex(buffer: ArrayBuffer): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", buffer);
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function formatMediaBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "0 B";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) {
    const kb = n / 1024;
    return `${kb % 1 === 0 ? kb.toFixed(0) : kb.toFixed(1)} KB`;
  }
  const mb = n / (1024 * 1024);
  return `${mb % 1 === 0 ? mb.toFixed(0) : mb.toFixed(1)} MB`;
}

export function parseDispositionFileName(header: string | null): string | null {
  if (!header) return null;
  const match = /filename="([^"\r\n]+)"/i.exec(header);
  if (!match) return null;
  const cleaned = match[1].replace(/[/\\]/g, "").trim();
  if (!cleaned || cleaned === "." || cleaned === ".." || cleaned.length > 200) return null;
  for (let i = 0; i < cleaned.length; i++) {
    const code = cleaned.charCodeAt(i);
    if (code < 32 || code === 127) return null;
  }
  return cleaned;
}

export const object = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
export function exact(v: Record<string, unknown>, keys: readonly string[]): boolean { return Object.keys(v).every(k => keys.includes(k)); }
const SLOTS = new Set<string>(RECORD_SLOT_VERBS);
/** Native screen reads except generic tool calls, plus the hosted reads. */
export const SCREEN_READ_VERBS: ReadonlySet<string> = new Set([
  "records.list", "records.show", "catalog.status", "segments.list", "segments.show",
  "exclusions.list", "exclusions.show", "suppressions.list", "audience.preview",
  "content.list", "content.show", "content.render", "proposals.list",
  "proposals.show", "proposals.render", "sends.list", "sends.show",
  "smtp.show", "origin.show", "screen.route.patch", "screen.preview.show",
  "screen.preview.clear", "whatsapp.status", "whatsapp.conversations.list",
  "whatsapp.conversations.show", "whatsapp.messages", "whatsapp.reply.status",
  "whatsapp.templates.list", "whatsapp.template.show", "whatsapp.template.status",
  "whatsapp.broadcasts.list", "whatsapp.broadcast.show", "whatsapp.broadcast.estimate",
  "whatsapp.broadcast.results", "whatsapp.draft.show", "whatsapp.ai_rules.list", "campaign-work.show", "calendar.query", "records.aggregate", "works.query", "works.get",
  "brands.list", "brands.show", "media.artifact.read", "mcp.connections.list",
]);
const READ_ONLY_CALL_MESSAGE = "a read-only screen admits only read operations";

export function serverErrorCode(value: unknown): string | undefined {
  if (!object(value)) return undefined;
  if (typeof value.code === "string" && value.code.trim()) return value.code.trim();
  if (object(value.error) && typeof value.error.code === "string" && value.error.code.trim()) return value.error.code.trim();
  return undefined;
}

export function serverErrorCheck(value: unknown): string | undefined {
  if (!object(value)) return undefined;
  if (typeof value.check === "string" && value.check.trim()) return value.check.trim();
  if (object(value.error) && typeof value.error.check === "string" && value.error.check.trim()) return value.error.check.trim();
  return undefined;
}

export function serverErrorText(value: unknown): string | null {
  if (!object(value)) return null;
  if (typeof value.error === "string" && value.error.trim()) return value.error.trim();
  if (object(value.error) && typeof value.error.message === "string" && value.error.message.trim()) return value.error.message.trim();
  if (typeof value.text === "string" && value.text.trim()) return value.text.trim();
  if (typeof value.message === "string" && value.message.trim()) return value.message.trim();
  return null;
}

function isNonReadOperation(operation?: RecordCallVerb | RecordSlotVerb): boolean {
  if (operation === undefined) return false;
  return SLOTS.has(operation) || ((RECORD_CALL_VERBS as readonly string[]).includes(operation) && !SCREEN_READ_VERBS.has(operation));
}

export function classifyNonFatalForbidden(error: unknown, operation?: RecordCallVerb | RecordSlotVerb): ActionRefusal | null {
  if (!(error instanceof ApiError) || error.status !== 403) return null;
  // CAD-2691: an owner-only refusal is the app's to present, on a read as on a write; the mount stays.
  if (error.code === "owner_required" && !error.check) {
    return { code: "owner_required", text: isNonReadOperation(operation) ? "Only a workspace owner can perform this action." : "Only a workspace owner can view this." };
  }
  if (!isNonReadOperation(operation)) return null;
  if (!error.code && (error.check === "member_role" || error.check === "approver_not_allowed")) {
    return { code: "owner_required", text: "Only a workspace owner can perform this action." };
  }
  if ((!error.code && error.check === "read_only") || (error.code === "forbidden" && !error.check && error.message.trim().toLowerCase() === READ_ONLY_CALL_MESSAGE)) {
    return { code: "forbidden", text: "This screen is read-only; write actions are not permitted." };
  }
  if (error.code === "operation_not_declared" && !error.check) {
    return { code: "forbidden", text: "This operation is unavailable." };
  }
  return null;
}
const SECRET_FIELDS = new Set(["action_token", "confirmation_token", "confirmation_nonce", "confirm_token", "csv_confirm_token", "scope_proof", "password", "credentials", "credential", "secret", "session_key", "host_command"]);
/** Service-only DTO projection. Private CSV delegation stays in this closure. */
export function sanitized(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sanitized);
  if (!object(value)) return value;
  return Object.fromEntries(Object.entries(value).filter(([k]) => !SECRET_FIELDS.has(k)).map(([k, v]) => [k, sanitized(v)]));
}
const CONNECTION_REFUSAL_CODES = new Set([
  "needs_reconnect",
  "account_not_authorized",
  "connection_access_denied",
  "rate_limited",
  "upstream_unavailable",
  "upstream_rejected",
  "not_configured",
  "validation_failed",
  "capability_unavailable",
]);
export function classifyConnectionRefusal(error: unknown, operation?: RecordCallVerb | RecordSlotVerb): ActionRefusal | null {
  if (!operation?.startsWith("connections.") || !(error instanceof ApiError) || error.check) return null;
  if (!error.code || !CONNECTION_REFUSAL_CODES.has(error.code)) return null;
  const trimmed = error.message.trim();
  const text = trimmed.length > 0 && trimmed.length <= 240
    ? trimmed
    : "Cadence refused this request. Inspect fresh status before retrying an effect.";
  return { code: error.code, text };
}
export function refusal(error: unknown, operation?: RecordCallVerb | RecordSlotVerb): ActionRefusal {
  const status = error instanceof ApiError ? error.status : 0;
  // A lost answer does not prove a metered report did not run.
  if (operation === "connections.ads.report.read" && (status === 0 || status >= 500)) {
    return { code: "report_outcome_unknown", text: "The report outcome could not be verified." };
  }
  if (operation === "ads.investigation.start") {
    if (status === 0 || status >= 500) return { code: "unavailable", text: "The investigation outcome is unknown." };
    if (status === 409 && error instanceof ApiError) {
      switch (error.code) {
        case "invalid_record": return { code: error.code, text: "The saved Meta campaign or account is unavailable." };
        case "report_unavailable": return { code: error.code, text: "A qualified Meta report for this campaign is unavailable." };
        case "specialist_unavailable": return { code: error.code, text: "Exactly one eligible Ads Studio specialist is required." };
        case "owner_required": return { code: error.code, text: "Only a workspace owner can start this investigation." };
      }
    }
  }
  // The hosted create either rejects validation before writing or rolls it back.
  // Unknown outcomes must stay ambiguous so the screen cannot submit a duplicate.
  if (operation === "records.create" && status === 400 && error instanceof ApiError && error.code === "validation_failed") {
    return { code: "validation_failed", text: "The record was not created. Review its fields and try again." };
  }
  if (operation === "smtp.show" && error instanceof ApiError && status === 400 && (error.code === "smtp_sender_unbound" || error.code === "smtp_sender_revoked")) {
    return { code: error.code, text: "No live SMTP sender is bound. Configure a sender before sending." };
  }
  // CAD-1634 / CAD-2649: a WhatsApp refusal keeps the host's typed reason
  // (for example the door's `test_limit`, `window_closed`, or `stale_approval`),
  // so the screen and Official reply composer can name it.
  if (operation?.startsWith("whatsapp.") && error instanceof ApiError && (status === 400 || status === 409) && error.code && /^[A-Za-z0-9_-]{1,64}$/.test(error.code)) {
    const text = error.code === "window_closed"
      ? "The WhatsApp 24-hour reply window is closed. Send an approved template instead."
      : error.code === "stale_approval"
        ? "This prepared reply expired. Prepare it again."
        : error.code === "facts_changed"
          ? "That changed. Refresh before trying again."
          : error.code === "owner_required"
            ? "Only a workspace owner can perform this action."
            : "Cadence refused this request. Inspect fresh status before retrying an effect.";
    return { code: error.code, text };
  }
  // Apart from explicit sender-state codes on smtp.show, the child consumes
  // canonical classes (a revision_conflict must still reach the editor as conflict).
  // CAD-1656: the confirm-time recompute refusal keeps its own code.
  // CAD-1662: Works refusals keep their closed store vocabulary, so the screen
  // can tell a missing item from one blocked pending review.
  const WORKS_CODES = ["invalid", "forbidden", "not_found", "conflict", "needs_review", "facts_changed", "rejected", "unauthorized"];
  if (operation?.startsWith("works.") && error instanceof ApiError && status === 400 && error.code && WORKS_CODES.includes(error.code)) {
    return { code: error.code, text: "Cadence refused this Works request. Refresh before trying again." };
  }
  if (operation?.startsWith("catalog.") && error instanceof ApiError && status === 409 &&
      ["confirmation_required", "quote_changed", "grant_changed", "uncertain", "confirmation_invalid"].includes(error.code ?? ""))
    return { code: error.code!, text: error.message };
  if (status === 409 && error instanceof ApiError && error.code === "facts_changed") return { code: "facts_changed", text: "That changed. Refresh before trying again." };
  // CAD-1827: a stale campaign-work revision keeps its own code through the
  // bridge too. The app's stale-save recovery (re-read the row, keep the
  // operator's edits) is keyed on `stale_revision`, not on a generic
  // conflict, so collapsing it would strand the panel in an unusable state.
  if (operation?.startsWith("campaign-work.") && status === 409 && error instanceof ApiError && error.code === "stale_revision")
    return { code: "stale_revision", text: "These campaign work details changed. Reload them before saving again." };
  if (operation === "minutes.review" && status === 409 && error instanceof ApiError) {
    switch (error.code) {
      case "uncertain": return { code: error.code, text: "Draft generation is unconfirmed. Retry the same request to check its outcome." };
      case "write_applied_access_changed":
      case "write_applied_receipt_unavailable":
        return { code: error.code, text: "This approval was saved, but its updated record is unavailable. Reload the meeting." };
      case "review_pending": return { code: error.code, text: "A review is already awaiting approval. Reload the meeting." };
      case "review_closed": return { code: error.code, text: "That review has already been decided. Reload the meeting." };
    }
  }
  if (operation === "sends.approve" && error instanceof ApiError && error.code === "no_recipients") return { code: "no_recipients", text: "No one in this audience can be emailed." };
  const connRefusal = classifyConnectionRefusal(error, operation);
  if (connRefusal) return connRefusal;
  if (status === 403) {
    const nonFatal = classifyNonFatalForbidden(error, operation);
    if (nonFatal) return nonFatal;
  }
  const code = ({ 401: "unauthorized", 403: "forbidden", 404: "not_found", 409: "conflict", 503: "unavailable" } as Record<number, string>)[status] ?? "failed";
  return { code, text: status === 401 || status === 403 ? "This app's access is no longer available." : status === 409 ? "That changed. Refresh before trying again." : "Cadence refused this request. Inspect fresh status before retrying an effect." };
}
export type HostCommand = { operation: string; args: ActionArgs; conversation_id?: string | null };
export type ScreenRefusalReason = { status: number; code: string | null };
export interface RecordHost {
  current(): boolean;
  command(command: HostCommand): void;
  refused(reason?: ScreenRefusalReason): void;
  crmNavigation?: { location(): string | null; open(href: string): boolean };
  onMcpConnect?: (args: ActionArgs, signal?: AbortSignal) => Promise<ActionResult | undefined>;
}

/** Validate a `connections.connect` host_command payload (`{ url: "https://..." }` only). */
export function hostedConnectCommandUrl(args: Record<string, unknown>): string | null {
  const keys = Object.keys(args);
  if (keys.length !== 1 || keys[0] !== "url") return null;
  const raw = args.url;
  if (typeof raw !== "string" || raw.length === 0 || raw.length > 4096) return null;
  for (let i = 0; i < raw.length; i += 1) {
    const code = raw.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return null;
  }
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== "https:" || parsed.username || parsed.password) return null;
    return parsed.toString();
  } catch {
    return null;
  }
}
