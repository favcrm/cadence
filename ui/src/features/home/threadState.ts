import type { SseEvent } from "../../lib/sse";

/**
 * The master's thread as the Home screen holds it (CAD-328): the stored
 * entries in `seq` order, plus the operator's messages still on their
 * way (optimistic). No React here — the merge, the stream reducer and
 * the optimistic reconcile are unit-tested in plain node
 * (tests/thread.test.ts).
 *
 * - Entries are keyed by `seq`: a page, a stream frame and a replay
 *   after a reconnect all merge by it, so an entry seen twice is kept
 *   once and entries arriving out of order still read in order.
 * - A pending message carries the client-chosen message id it was sent
 *   with (`POST /messages {"message"}`); the stored `operator` entry
 *   carries the same id, and its arrival retires the pending one.
 */

export type ThreadRole = "operator" | "agent" | "system";
export type ThreadKind = "message" | "assistant_text" | "tool_call" | "tool_result" | "turn_result" | "artifact" | "image_job" | "video_job" | "hire_proposal" | "ticket_proposal" | "surface" | "connect_ref" | "record_ref" | "view_ref" | "project_ref" | "issue_ref" | "wiki_ref" | "deliverable_review" | "budget_summary" | "vendor_quote_compare" | "bill_match" | "external_signoff_link" | "meeting_capture" | "app_install_ref" | "share_request" | "access_request" | "context_receipt" | "incoming_delivery_ref";

/** One stored entry (`thread_read` / the stream's `entry` frame). */
export interface ThreadEntry {
  seq: number;
  role: ThreadRole | string;
  kind: ThreadKind | string;
  text: string;
  payload?: Record<string, unknown> | null;
  /** The queued message this entry belongs to. */
  message?: string | null;
  created?: string | null;
}

export interface PendingAttachment {
  id: string;
  name?: string;
  size?: number;
  mime?: string;
}

export interface PendingMessage {
  /** Client-chosen message id — a retry reuses it (one message, not two). */
  message: string;
  text: string;
  state: "sending" | "sent" | "failed";
  error?: string;
  /** CAD-1485 round-3 (member surface only): set when the send's
   *  delivery is genuinely unknown — a lost response, a transport/5xx
   *  failure, or a malformed/mismatching 2xx receipt. The member chat
   *  renders "Delivery unconfirmed" (opt-in label) with the same
   *  manual same-id retry/discard affordances; absent, every existing
   *  surface keeps the Master "not sent" reading unchanged. */
  delivery?: "unconfirmed";
  /** Epoch ms when it was first sent. */
  at: number;
  /** CAD-574: the cited needs subjects the send carried — a retry must
   *  resend the same refs or the daemon's idempotency check conflicts. */
  refs?: { kind: string; id: string; form?: string }[];
  /** CAD-1168: the retained-file ids the send carried (plus display metadata
   *  while pending). A retry resends `{id}` — sending text without them under
   *  the same message id is the daemon's content-conflict refusal. */
  attachments?: PendingAttachment[];
  /** CAD-1168: the verified app binding the send carried. A retry
   *  resends to this original destination, never the route's current
   *  installation/context. */
  app?: { install_id: string; context_id?: string };
  /** CAD-1337: selected Home conversation is part of the retry envelope. */
  conversation?: string;
}

export interface ThreadState {
  /** False when the master has no thread yet (`thread: null`). */
  exists: boolean;
  /** Server-issued Home conversation id; absent for legacy/unusable pages. */
  conversation?: string;
  /** The thread endpoint answered 404: no such agent is registered. */
  missing?: boolean;
  /** Older entries exist on the server than the ones held; null when
   *  the daemon cannot say (it predates backward reads). */
  moreBefore?: boolean | null;
  /** CAD-1700: the newest visible assistant reply's `seq` in the COMPLETE
   *  thread (`thread_read`'s `reply_seq`), independent of the loaded
   *  window. Absent on a daemon that predates it; entries never advance
   *  it, and a page never lowers it. */
  replySeq?: number;
  /** CAD-1853: the highest `seq` the daemon has SCANNED for this thread.
   *  A projection filters another source's cloud entries out of a page, so
   *  the scanned cursor can be ahead of every held entry; resuming the
   *  catch-up from it is what keeps a fully filtered page from being read
   *  again forever. Absent on a daemon that predates the page cursor. */
  cursor?: number;
  /** CAD-1853: the lowest `seq` the daemon has SCANNED BACKWARDS for this
   *  thread (`scanned_before` of the oldest page read). The oldest HELD entry
   *  is not a continuation point once a projection can hide a whole page —
   *  it may not move at all — so "earlier" continues below this boundary
   *  instead. Absent on a daemon that predates it. */
  older?: number;
  /** A server code means cloud history is incomplete, even with no entries. */
  cloudWithheld?: string | null;
  /** Orders availability observations independently of entry sequence. */
  cloudRevision?: number;
  /** Restoration needs a fresh tail, not catch-up past the evicted rows. */
  cloudRefreshNeeded?: boolean;
  entries: ThreadEntry[];
  pending: PendingMessage[];
}

export const EMPTY_THREAD: ThreadState = { exists: false, entries: [], pending: [] };

/** A value from the wire as an entry, or null when it is not one. */
export function asEntry(value: unknown): ThreadEntry | null {
  if (!value || typeof value !== "object") return null;
  const v = value as Record<string, unknown>;
  const seq = typeof v.seq === "number" ? v.seq : Number(v.seq);
  if (!Number.isInteger(seq) || seq <= 0) return null;
  return {
    seq,
    role: typeof v.role === "string" ? v.role : "system",
    kind: typeof v.kind === "string" ? v.kind : "message",
    text: typeof v.text === "string" ? v.text : "",
    payload:
      v.payload && typeof v.payload === "object" ? (v.payload as Record<string, unknown>) : null,
    message: typeof v.message === "string" ? v.message : null,
    // The daemon sends epoch seconds (f64); the UI keeps an ISO string.
    created:
      typeof v.created === "string"
        ? v.created
        : typeof v.created === "number" && Number.isFinite(v.created)
          ? new Date(v.created * 1000).toISOString()
          : null,
  };
}

/** The hosted API marks its own redacted continuation; client-chosen
 *  message ids and text alone never make a decision note. */
export function toolApprovalDecisionId(entry: ThreadEntry): string | null {
  if (entry.role !== "system" || entry.kind !== "tool_approval_decision") return null;
  return /^decision:([a-f0-9]{32})$/.exec(entry.message ?? "")?.[1] ?? null;
}

/** Only server provenance marks a cloud row, including routed local copies. */
export function isCloudEntry(entry: ThreadEntry): boolean {
  return entry.payload != null &&
    (Object.prototype.hasOwnProperty.call(entry.payload, "cloud_agent") ||
      entry.payload.source === "cloud_agent");
}

/** Absent page metadata is clean; a present malformed/unknown code is not. */
export function pageCloudWithheld(page: { cloud_withheld?: unknown }): string | null {
  if (!Object.prototype.hasOwnProperty.call(page, "cloud_withheld")) return null;
  return typeof page.cloud_withheld === "string" && page.cloud_withheld.trim() !== ""
    ? page.cloud_withheld
    : "unknown";
}

function withCloudWithheld(state: ThreadState, code: string | null): ThreadState {
  const entries = code === null ? state.entries : state.entries.filter((e) => !isCloudEntry(e));
  return {
    ...state,
    cloudWithheld: code,
    cloudRevision: (state.cloudRevision ?? 0) + 1,
    cloudRefreshNeeded: code === null
      ? state.cloudRefreshNeeded || state.cloudWithheld != null
      : false,
    entries,
  };
}

/** The highest stored `seq` — the resume cursor; null with none. */
export function lastSeq(state: ThreadState | null): number | null {
  const entries = state?.entries ?? [];
  return entries.length ? entries[entries.length - 1].seq : null;
}

/** The forward resume cursor: every stored row at or below it has been
 *  scanned, including rows a projection filtered out. */
export function resumeSeq(state: ThreadState | null): number | null {
  const seq = Math.max(state?.cursor ?? 0, lastSeq(state) ?? 0);
  return seq > 0 ? seq : null;
}

/** A visible agent reply — the same rule as the daemon's complete
 *  watermark: agent `assistant_text`/`turn_result`, nonblank after the
 *  ECMAScript whitespace trim `String.prototype.trim` applies. */
function isReplyEntry(e: ThreadEntry): boolean {
  return (
    e.role === "agent" &&
    (e.kind === "assistant_text" || e.kind === "turn_result") &&
    e.text.trim() !== ""
  );
}

/**
 * Fold entries into the state: dedupe by `seq`, keep `seq` order, and
 * retire every pending message whose stored operator entry arrived.
 * Returns the same object when nothing changed.
 */
export function mergeEntries(state: ThreadState | null, incoming: ThreadEntry[]): ThreadState {
  const base = state ?? EMPTY_THREAD;
  if (incoming.length === 0) return base;
  const bySeq = new Map<number, ThreadEntry>();
  for (const e of base.entries) bySeq.set(e.seq, e);
  let changed = false;
  // A live/folded visible reply is itself authoritative (CAD-1700): a
  // streamed answer advances the watermark even before a page carries
  // it. Non-reply and blank entries never do; a page can only raise it.
  const previousReply = base.replySeq ?? 0;
  let replySeq = previousReply;
  for (const e of incoming) {
    if (base.cloudWithheld != null && isCloudEntry(e)) continue;
    if (bySeq.get(e.seq) !== e) changed = true;
    bySeq.set(e.seq, e);
    if (isReplyEntry(e) && e.seq > replySeq) replySeq = e.seq;
  }
  const entries = changed ? [...bySeq.values()].sort((a, b) => a.seq - b.seq) : base.entries;
  const stored = new Set(
    entries.filter((e) => e.role === "operator" && e.message).map((e) => e.message as string),
  );
  const pending = base.pending.filter((p) => !stored.has(p.message));
  const replyAdvanced = replySeq > previousReply;
  if (!changed && pending.length === base.pending.length && base.exists && !replyAdvanced) {
    return base;
  }
  return {
    ...base,
    exists: true,
    missing: false,
    entries,
    pending,
    ...(replySeq > 0 ? { replySeq } : {}),
  };
}

/** Fold entries and independent cloud-availability frames from the stream.
 *  `onEntry` sees each well-formed `entry` frame once, before it is merged —
 *  the engine's turn-boundary hook (a committed `turn_result` retires the
 *  live preview), so the parsed entry is not read twice. */
export function reduceFrame(
  state: ThreadState | null,
  event: SseEvent,
  onEntry?: (entry: ThreadEntry) => void,
): ThreadState {
  const base = state ?? EMPTY_THREAD;
  if (event.type === "cloud_withheld") {
    let status: unknown;
    try {
      status = JSON.parse(event.data);
    } catch {
      return withCloudWithheld(base, "unknown");
    }
    const wire = status !== null && typeof status === "object"
      ? status as { cloud_withheld?: unknown }
      : { cloud_withheld: undefined };
    return withCloudWithheld(base, wire.cloud_withheld === null
      ? null
      : pageCloudWithheld({ cloud_withheld: wire.cloud_withheld }));
  }
  if (event.type !== "entry") return base;
  let parsed: unknown;
  try {
    parsed = JSON.parse(event.data);
  } catch {
    return base;
  }
  const entry = asEntry(parsed);
  if (!entry) return base;
  onEntry?.(entry);
  return mergeEntries(base, [entry]);
}

export function pageConversation(page: { thread?: unknown }): string | undefined {
  const thread = page.thread;
  return thread && typeof thread === "object" && "id" in thread &&
    typeof thread.id === "string" && thread.id.length > 0 ? thread.id : undefined;
}

/** A page from `GET /api/threads/<alias>` folded into the state. */
export function mergePage(
  state: ThreadState | null,
  page: { thread?: unknown; entries?: unknown[]; reply_seq?: unknown; cloud_withheld?: unknown },
): ThreadState {
  const entries = (page.entries ?? []).map(asEntry).filter((e): e is ThreadEntry => e !== null);
  const merged = mergeEntries(withCloudWithheld(state ?? EMPTY_THREAD, pageCloudWithheld(page)), entries);
  // The page reports the COMPLETE thread's reply watermark, so keep the
  // maximum: a bounded, forward or older page (and a live frame that
  // carries only an entry) can never erase a reply it does not hold.
  const reply =
    typeof page.reply_seq === "number" &&
    Number.isSafeInteger(page.reply_seq) &&
    page.reply_seq >= 0
      ? page.reply_seq
      : undefined;
  const withReply =
    reply === undefined
      ? merged
      : { ...merged, replySeq: Math.max(merged.replySeq ?? 0, reply) };
  const found = withReply.missing ? { ...withReply, missing: false } : withReply;
  // A status-only update has no thread field and supplies no new rows.
  const conversation = !("thread" in page) && !entries.length ? found.conversation : pageConversation(page);
  const exists = found.exists || page.thread != null;
  if (found.exists === exists && found.conversation === conversation) return found;
  return { ...found, exists, conversation };
}

/** Add an optimistic message (or mark a retried one sending again). */
export function addPending(
  state: ThreadState | null,
  message: string,
  text: string,
  at: number,
  refs?: { kind: string; id: string; form?: string }[],
  attachments?: PendingAttachment[],
  app?: { install_id: string; context_id?: string },
  conversation?: string,
): ThreadState {
  const base = state ?? EMPTY_THREAD;
  const rest = base.pending.filter((p) => p.message !== message);
  return { ...base, pending: [...rest, { message, text, state: "sending", at, refs, attachments, app, conversation }] };
}

/** The POST answered: sent (awaiting its stored entry) or failed. */
export function settlePending(
  state: ThreadState | null,
  message: string,
  outcome: { ok: true } | { ok: false; error: string },
): ThreadState {
  const base = state ?? EMPTY_THREAD;
  if (!base.pending.some((p) => p.message === message)) return base;
  const error = "error" in outcome ? outcome.error : undefined;
  return {
    ...base,
    pending: base.pending.map((p): PendingMessage =>
      p.message !== message
        ? p
        : error === undefined
          ? { ...p, state: "sent", error: undefined }
          : { ...p, state: "failed", error },
    ),
  };
}

/** Drop a failed optimistic message the operator gave up on. */
export function discardPending(state: ThreadState | null, message: string): ThreadState {
  const base = state ?? EMPTY_THREAD;
  return { ...base, pending: base.pending.filter((p) => p.message !== message) };
}
