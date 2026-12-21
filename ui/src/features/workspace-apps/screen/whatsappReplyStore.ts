import { onPrivateSessionReset } from "../../../lib/privateSession";
import { object, type recordServices } from "./screenServices";
import type {
  WhatsAppComposeProvider,
  WhatsAppOutboundEchoMessage,
  WhatsAppReplyAvailability,
} from "./screenProtocol";

const ALLOWED_IMAGE_MIMES = new Set(["image/jpeg", "image/jpg", "image/png", "image/webp"]);
const ALLOWED_NON_IMAGE_MIMES = [
  "video/mp4", "video/webm",
  "audio/mpeg", "audio/ogg", "audio/mp4", "audio/aac", "audio/wav", "audio/webm",
  "application/pdf", "text/plain", "text/csv",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  "application/vnd.openxmlformats-officedocument.presentationml.presentation",
];
const ALLOWED_OUTBOUND_MIMES = new Set([
  ...ALLOWED_IMAGE_MIMES,
  ...ALLOWED_NON_IMAGE_MIMES,
  "audio/mp3", "audio/x-m4a", "audio/m4a", "audio/x-wav", "audio/wave",
]);
const ALLOWED_IMAGE_EXTS = new Set([".jpg", ".jpeg", ".png", ".webp"]);
const ALLOWED_NON_IMAGE_EXTS = [
  ".mp4", ".webm", ".mp3", ".ogg", ".m4a", ".aac", ".wav", ".pdf", ".txt", ".csv", ".docx", ".xlsx", ".pptx",
];
const ALLOWED_OUTBOUND_EXTS = new Set([...ALLOWED_IMAGE_EXTS, ...ALLOWED_NON_IMAGE_EXTS]);

export const ATTACH_ACCEPT = [
  "image/jpeg", "image/png", "image/webp",
  ...ALLOWED_NON_IMAGE_MIMES,
  [...ALLOWED_IMAGE_EXTS, ...ALLOWED_NON_IMAGE_EXTS].join(","),
].join(",");

export function classifyLocalAttachment(file: File): "image" | "other" | null {
  const mime = (file.type || "").split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (mime !== "") {
    if (!ALLOWED_OUTBOUND_MIMES.has(mime)) return null;
    return ALLOWED_IMAGE_MIMES.has(mime) ? "image" : "other";
  }
  const dot = file.name.lastIndexOf(".");
  const ext = dot > 0 ? file.name.slice(dot).toLowerCase() : "";
  if (!ALLOWED_OUTBOUND_EXTS.has(ext)) return null;
  return ALLOWED_IMAGE_EXTS.has(ext) ? "image" : "other";
}

export interface WhatsAppReplySelection {
  conversationId: string;
  actionToken?: string;
  provider?: WhatsAppComposeProvider;
  receiptScope: string;
  services: ReturnType<typeof recordServices>;
  current(): boolean;
  announceAvailability?(state: WhatsAppReplyAvailability): void;
  announceInset?(px: number): number | undefined;
  announce(dirty: boolean, refresh?: boolean): void;
  draftScope?: string;
  preserveTextDrafts?: boolean;
  announceOutboundEcho?(echo: Omit<WhatsAppOutboundEchoMessage, "v" | "op">): void;
  onSentRefreshUnread?(): void;
}

export type Recipient = {
  workRef: string;
  label: string;
  reference: string | null;
  replyMode?: "freeform" | "template_only";
  freeformUntil?: string | null;
};

export type RecipientCheck =
  | { recipient: Recipient; windowClosed?: boolean; retryable?: never; bound?: never }
  | { recipient: null; windowClosed?: never; retryable?: boolean; bound?: Recipient };

export const sameRecipient = (left: Recipient | null, right: Recipient) =>
  left?.workRef === right.workRef && left.label === right.label;

export type Outcome = "unsent" | "failed" | "uncertain" | "accepted" | "sent";

const PHONE = /^\+[1-9]\d{7,14}$/;
const WORK_REF = /^lw_[0-9a-f]{32}_[0-9a-f]{64}$/;
export const EFFECT = /^wae_[0-9a-f]{32}$/;
export const OFFICIAL_EFFECT = /^[A-Za-z0-9_.:-]{1,128}$/;
export const AUTO_POLL_DELAYS_MS = [300, 700, 1_200, 1_600, 2_200] as const;
export const ACCEPTED_POLL_DELAYS_MS = [500, 1_000, 2_000, 3_500] as const;
export const VERIFY_HINT_DELAY_MS = 300;

export type StatusTone = "uncertain" | "failed";

// Retain only unresolved uncertain sends across navigation so an interrupted
// confirmation cannot accidentally authorize a duplicate reply.
export const replyRecovery = new Map<string, string>();
const DRAFT_STORAGE_KEY = "cadence:wa-drafts:v1";
const MAX_DRAFTS = 50;
const DRAFT_KEY_SEP = "\u0000";
const replyDrafts = new Map<string, string>();
const draftListeners = new Set<() => void>();
let draftsLoaded = false;

function draftStorageKey(scope: string, provider: WhatsAppComposeProvider, conversationId: string): string {
  return `${scope}${DRAFT_KEY_SEP}${provider}${DRAFT_KEY_SEP}${conversationId}`;
}

function loadReplyDrafts(): void {
  if (draftsLoaded) return;
  draftsLoaded = true;
  if (typeof sessionStorage === "undefined") return;
  try {
    const raw = sessionStorage.getItem(DRAFT_STORAGE_KEY);
    if (!raw) return;
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return;
    for (const entry of parsed.slice(-MAX_DRAFTS)) {
      if (
        Array.isArray(entry) &&
        entry.length === 2 &&
        typeof entry[0] === "string" &&
        typeof entry[1] === "string" &&
        entry[1].length > 0
      ) {
        replyDrafts.set(entry[0], entry[1].slice(0, 4096));
      }
    }
  } catch {
    // Ignore storage unavailability or malformed entries.
  }
}

function persistReplyDrafts(): void {
  if (typeof sessionStorage === "undefined") return;
  try {
    if (replyDrafts.size === 0) {
      sessionStorage.removeItem(DRAFT_STORAGE_KEY);
      return;
    }
    sessionStorage.setItem(DRAFT_STORAGE_KEY, JSON.stringify([...replyDrafts.entries()]));
  } catch {
    // Ignore quota / storage restrictions.
  }
}

function emitDraftListeners(): void {
  for (const listener of draftListeners) listener();
}

export function readWhatsAppDraft(scope: string, provider: WhatsAppComposeProvider, conversationId: string): string {
  loadReplyDrafts();
  return replyDrafts.get(draftStorageKey(scope, provider, conversationId)) ?? "";
}

export function writeWhatsAppDraft(
  scope: string,
  provider: WhatsAppComposeProvider,
  conversationId: string,
  text: string,
): void {
  loadReplyDrafts();
  const key = draftStorageKey(scope, provider, conversationId);
  const prev = replyDrafts.get(key) ?? "";
  if (prev === text) return;
  if (text === "") {
    replyDrafts.delete(key);
  } else {
    replyDrafts.delete(key);
    replyDrafts.set(key, text.slice(0, 4096));
    while (replyDrafts.size > MAX_DRAFTS) {
      const oldest = replyDrafts.keys().next().value;
      if (oldest === undefined) break;
      replyDrafts.delete(oldest);
    }
  }
  persistReplyDrafts();
  emitDraftListeners();
}

export function getWhatsAppDraftPreviews(draftScope: string): Record<string, string> {
  loadReplyDrafts();
  const prefix = `${draftScope}${DRAFT_KEY_SEP}`;
  const previews: Record<string, string> = {};
  for (const [key, value] of replyDrafts.entries()) {
    if (!key.startsWith(prefix)) continue;
    const parts = key.split(DRAFT_KEY_SEP);
    const conversationId = parts[2];
    const trimmed = value.replace(/\s+/g, " ").trim();
    if (!conversationId || !trimmed) continue;
    previews[conversationId] = trimmed.length > 140 ? `${trimmed.slice(0, 139)}…` : trimmed;
  }
  return previews;
}

export function subscribeWhatsAppDrafts(listener: () => void): () => void {
  draftListeners.add(listener);
  return () => {
    draftListeners.delete(listener);
  };
}

onPrivateSessionReset(() => {
  replyRecovery.clear();
  replyDrafts.clear();
  draftsLoaded = true;
  if (typeof sessionStorage !== "undefined") {
    try {
      sessionStorage.removeItem(DRAFT_STORAGE_KEY);
    } catch {
      // Ignore storage cleanup errors.
    }
  }
  emitDraftListeners();
});

export const receiptKey = (selection: WhatsAppReplySelection, recipient: Recipient) =>
  `${selection.receiptScope}:${selection.provider ?? "linked"}:${recipient.workRef}`;

export function settleReceipt(key: string, effectId: string, outcome: Outcome): void {
  if (outcome === "uncertain") return;
  if (replyRecovery.get(key) === effectId) replyRecovery.delete(key);
}

export async function recipientFor(selection: WhatsAppReplySelection, ref = selection.conversationId, signal?: AbortSignal): Promise<RecipientCheck> {
  if (!selection.current() || signal?.aborted) return { recipient: null };
  const provider: WhatsAppComposeProvider = selection.provider ?? "linked";
  const result = await selection.services.call("whatsapp.conversations.show", { provider, conversation_id: ref }, { signal });
  if (!result.ok) return { recipient: null, retryable: result.refusal.code === "unavailable" };
  if (signal?.aborted || !selection.current() || !object(result.data)) return { recipient: null };
  const data = result.data;
  const id = selection.conversationId;
  if (data.contract !== "agenticos.whatsapp-door.v1" || data.conversationId !== id || !object(data.contact)) {
    return { recipient: null };
  }
  if (provider === "official") {
    const channelState = object(data.channelState) ? data.channelState : null;
    const rawReplyMode = data.replyMode ?? channelState?.replyMode;
    const replyMode = rawReplyMode === "freeform" || rawReplyMode === "template_only" ? rawReplyMode : undefined;
    const rawUntil = data.freeformUntil ?? channelState?.freeformUntil;
    const freeformUntil = typeof rawUntil === "string" ? rawUntil : null;
    const untilMs = freeformUntil ? Date.parse(freeformUntil) : NaN;
    const windowClosed = replyMode !== "freeform" || (Number.isFinite(untilMs) && untilMs <= Date.now());
    const phone = typeof data.contact.phone === "string" && PHONE.test(data.contact.phone) ? data.contact.phone : null;
    const name = typeof data.contact.name === "string" && data.contact.name.length <= 160 ? data.contact.name.trim() : "";
    return {
      recipient: {
        workRef: id,
        label: [name !== phone ? name : "", phone].filter(Boolean).join(" · "),
        reference: phone ? null : id,
        ...(replyMode ? { replyMode } : {}),
        freeformUntil,
      },
      ...(windowClosed ? { windowClosed: true } : {}),
    };
  }
  if (typeof data.workRef !== "string" || !WORK_REF.test(data.workRef)) return { recipient: null };
  const address = /^([1-9]\d{7,14})(?::\d{1,5})?@s\.whatsapp\.net$/.exec(id);
  const phone = id.endsWith("@g.us") ? null
    : address ? `+${address[1]}`
    : typeof data.contact.phone === "string" && PHONE.test(data.contact.phone) ? data.contact.phone : null;
  const name = typeof data.contact.name === "string" && data.contact.name.length <= 160 ? data.contact.name.trim() : "";
  return { recipient: { workRef: data.workRef, label: [name !== phone ? name : "", phone].filter(Boolean).join(" · "), reference: phone ? null : id } };
}

export function recordedState(state: unknown): Outcome {
  // A status read can race a confirmation still in flight. Prepared alone is not a refusal.
  if (state === "expired") return "unsent";
  if (state === "not_executed") return "failed";
  if (state === "pending") return "accepted";
  return state === "sent" || state === "accepted" || state === "failed" ? state : "uncertain";
}
