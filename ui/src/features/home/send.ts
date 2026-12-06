import { createContext } from "react";
import { api } from "../../lib/api";
import { resources } from "../../lib/resources";
import { usingPrivateOperation, type PrivateOperation } from "../../lib/privateSession";
import type { ThreadRef } from "../../lib/types";
import { MASTER } from "./master";
import { addPending, newMessageId, settlePending, type PendingAttachment } from "./thread";

/** A member or app chat supplies its own sender; absence preserves the native/owner path. */
export const SurfaceSenderContext = createContext<{
  canSend: boolean;
  draftScope: string;
  /** `"member"` requires durable UUID `form`/`form_seq`; `"app"` prefers it and falls back to `entry.seq`. */
  refKind?: "member" | "app";
  send: (text: string, message: string, ref: ThreadRef) => void;
} | null>(null);

export function memberSurfaceRef(entry: { payload?: Record<string, unknown> | null }): ThreadRef | null {
  const seq = entry.payload?.form_seq;
  const form = entry.payload?.form;
  if (typeof seq !== "number" || !Number.isSafeInteger(seq) || seq <= 0 ||
      typeof form !== "string" || !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(form)) return null;
  return { kind: "surface", id: String(seq), form };
}

/** Resolve the answer ref for an A2UI surface under an active sender context. */
export function resolveSurfaceRef(
  entry: { seq: number; payload?: Record<string, unknown> | null },
  sender: { refKind?: "member" | "app" } | null,
): ThreadRef | null {
  const seqRef = Number.isSafeInteger(entry.seq) && entry.seq > 0
    ? ({ kind: "surface", id: String(entry.seq) } as const)
    : null;
  if (!sender) return seqRef;
  if (sender.refKind === "app") return memberSurfaceRef(entry) ?? seqRef;
  return memberSurfaceRef(entry);
}

/** Queue `text` to the master: optimistic entry, reconciled by message id.
 *  `refs` are the needs-me subjects an Ask-master draft cites — they
 *  ride `thread_send`'s `refs` onto the entry's payload (CAD-574).
 *  `attachments` are the retained chat-file ids (CAD-1168): the
 *  pending row carries them so a Retry resends the exact same
 *  envelope — a resend without them is the daemon's content
 *  conflict, not the message the operator sent. */
export function sendToMaster(
  text: string,
  message = newMessageId(),
  refs?: ThreadRef[],
  attachments?: PendingAttachment[],
  conversation?: string,
  operation?: PrivateOperation,
  mediaRefs?: { asset_id: string; revision: number; sha256: string }[],
): Promise<{ ok: true } | { ok: false; error: string }> {
  const body = text.trim();
  if (!body) return Promise.resolve({ ok: false, error: "Nothing to send." });
  const store = resources.masterThread;
  return usingPrivateOperation(operation, async (op) => {
    try {
      op.assertCurrent();
      store.write((s) => addPending(s, message, body, Date.now(), refs, attachments, undefined, conversation));
      await api.threadSend(MASTER, body, message, refs, undefined, conversation, attachments, op, mediaRefs);
      op.assertCurrent();
      store.write((s) => settlePending(s, message, { ok: true }));
      // The send queued a turn — refresh the header's state soon.
      void resources.masterState.refresh();
      return { ok: true as const };
    } catch (e: unknown) {
      const error = e instanceof Error ? (e.message || "The private session changed") : String(e);
      store.write((s) => settlePending(s, message, { ok: false, error }));
      return { ok: false as const, error };
    }
  }).catch((e: unknown) => {
    const error = e instanceof Error ? (e.message || "The private session changed") : String(e);
    store.write((s) => settlePending(s, message, { ok: false, error }));
    return { ok: false as const, error };
  });
}
