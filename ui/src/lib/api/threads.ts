import { ApiError } from "../apiError";
import { sendMasterMessageViaSocket } from "../boardSocket";
import { notifyPrivateSessionRequired, usingPrivateOperation, type PrivateOperation } from "../privateSession";
import { sessionHeaders } from "../sessionKey";
import type { ThreadRef } from "../types";
import { get, post, refusedUpload, unwrapPostJson } from "./http";

/** The native daemon-minted retained-file row `POST /api/chat/upload` answers
 *  (CAD-1168): the id is the only handle; metadata is server-derived. A hosted
 *  board answers `HostedChatFileReceipt` instead. */
export interface NativeChatFileRow {
  id: string;
  sha256: string;
  size: number;
  mime: string;
  name: string;
  scope: string;
  context_id: string;
  uploader: string;
  user_id: string;
  thread_id: string;
  location_version: 1;
  created: number;
}

/** The hosted tenant board's `POST /api/chat/upload` receipt (AOS-510,
 *  agenticos-v2 `upload-routes.ts`): no native scope/user/thread proofs
 *  exist there, only the `chf-` id, the content hash and the conversation
 *  the file was stored under. A send names it by `attachments: [{id}]`. */
export interface HostedChatFileReceipt {
  id: string;
  sha256: string;
  size: number;
  mime: string;
  name: string;
  conversation: string;
  created: number;
}

/** A send carries only `{id}`; the composer store also keeps `name` and `mime`, which both receipts carry. */
export type ChatFileRow = NativeChatFileRow | HostedChatFileReceipt;

/** Validate the upload receipt (native ChatFile::to_json or the hosted receipt) before a row can become
 *  ready. This checks the wire shape only; native scope proofs remain the
 *  authority for upload and later reads. */
export function decodeChatFileRow(value: unknown): ChatFileRow {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("upload returned an invalid attachment receipt — retry or remove the file");
  }
  const row = value as Record<string, unknown>;
  // The two receipts are told apart by `conversation`, which no native row
  // carries. A row naming it is held to the hosted shape alone and may not
  // also carry native identity fields; neither shape borrows the other's.
  if ("conversation" in row) return decodeHostedReceipt(row);
  if (
    typeof row.id !== "string" || !/^chf-[0-9a-f]{32}$/.test(row.id) ||
    typeof row.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(row.sha256) ||
    typeof row.size !== "number" || !Number.isSafeInteger(row.size) || row.size <= 0 ||
    typeof row.mime !== "string" || row.mime.length === 0 ||
    typeof row.name !== "string" || row.name.trim().length === 0 ||
    typeof row.scope !== "string" || row.scope.length === 0 ||
    typeof row.context_id !== "string" ||
    typeof row.uploader !== "string" || row.uploader.length === 0 ||
    typeof row.user_id !== "string" || !/^acu-[0-9a-f]{32}$/.test(row.user_id) ||
    typeof row.thread_id !== "string" || row.thread_id.length === 0 ||
    row.location_version !== 1 ||
    typeof row.created !== "number" || !Number.isFinite(row.created)
  ) {
    throw new Error("upload returned an invalid attachment receipt — retry or remove the file");
  }
  return row as unknown as NativeChatFileRow;
}

export function decodeHostedReceipt(row: Record<string, unknown>): HostedChatFileReceipt {
  if (
    typeof row.id !== "string" || !/^chf-[0-9a-f]{32}$/.test(row.id) ||
    typeof row.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(row.sha256) ||
    typeof row.size !== "number" || !Number.isSafeInteger(row.size) || row.size <= 0 ||
    typeof row.mime !== "string" || row.mime.length === 0 ||
    typeof row.name !== "string" || row.name.trim().length === 0 ||
    typeof row.conversation !== "string" || row.conversation.length === 0 ||
    typeof row.created !== "number" || !Number.isFinite(row.created) ||
    ["scope", "context_id", "uploader", "user_id", "thread_id", "location_version"].some((k) => k in row)
  ) {
    throw new Error("upload returned an invalid attachment receipt — retry or remove the file");
  }
  return row as unknown as HostedChatFileReceipt;
}

/** Immutable native selector for a retained file. Home may carry its
 *  real conversation id without an app binding; app destinations also
 *  carry the install and optional context. */
export type ChatFileDestination =
  | { install_id: string; conversation: string; context_id?: string }
  | { conversation: string };

/** `GET /api/threads/<alias>` — `thread` is null until the first message. */
export interface ThreadPage {
  alias?: string;
  thread: { id: string; alias: string; created: string; updated: string } | null;
  entries: unknown[];
  cursor?: number;
  /** Backward reads (`tail`/`before`): older entries remain. */
  more_before?: boolean;
  /** Backward reads: the lowest seq the page scanned — the `before`
   *  continuation past rows a projection filtered out. */
  scanned_before?: number;
  /** Forward reads: the scan filled the page, so raw rows may remain. */
  more_after?: boolean;
  /** Cloud content is incomplete/unavailable; ordinary rows and cursors remain usable. */
  cloud_withheld?: string;
  /** CAD-1700: the complete thread's newest visible assistant reply seq
   *  (0 when none), independent of the page cursor. */
  reply_seq?: number;
}

/** `GET /api/threads/<alias>` — one page after `after`. */
export const thread = (
  alias: string,
  at: { after?: number; before?: number; tail?: boolean; limit?: number; conversation?: string } = {},
) => {
  const q = new URLSearchParams({ limit: String(at.limit ?? 200) });
  // CAD-1098: a selector only — the daemon validates it (404 creates nothing).
  if (at.conversation) q.set("conversation", at.conversation);
  if (at.tail) q.set("tail", "1");
  else if (at.before !== undefined) q.set("before", String(at.before));
  else q.set("after", String(at.after ?? 0));
  return get<ThreadPage>(`/api/threads/${encodeURIComponent(alias)}?${q.toString()}`);
};

/** `POST /api/threads/master/conversations {kind:"recruit"}` (CAD-1772):
 *  find-or-create the master's single Recruit conversation. */
export const recruitConversation = () =>
  post<{ conversation: { id: string } }>("/api/threads/master/conversations", { kind: "recruit" });

/** `POST /api/threads/<alias>/messages` — `message` makes a retry idempotent.
 *  `refs` are the needs-me subjects the message cites (CAD-574 "Ask
 *  master"): they land on the entry's payload, never in the text.
 *  `app` is the shell chat's current installation/context (CAD-802):
 *  never authority — the daemon proves both against its store and
 *  stamps the verified binding on the entry, refusing anything else.
 *  `expectedRecipientUid` (CAD-1591) is an identity constraint, not
 *  authority: the contextual Threads reply pins the recorded sender it
 *  is answering, and the daemon refuses before any side effect when
 *  the alias now names a different uid. Ordinary sends omit it. */
export const threadSend = async (
  alias: string,
  text: string,
  message: string,
  refs?: ThreadRef[],
  app?: { install_id: string; context_id?: string },
  conversation?: string,
  attachments?: { id: string }[],
  operation?: PrivateOperation,
  mediaRefs?: { asset_id: string; revision: number; sha256: string }[],
  expectedRecipientUid?: string,
): Promise<Record<string, unknown>> => {
  const payload: Record<string, unknown> = {
    text,
    message,
    ...(refs && refs.length > 0 ? { refs } : {}),
    ...(app ? { app } : {}),
    // CAD-1098: only a selector; the daemon resolves scope, subject and install.
    ...(conversation ? { conversation } : {}),
    // CAD-1168: `chf-…` ids of retained uploads — the daemon checks
    // grammar and existence, never the client's metadata.
    ...(attachments && attachments.length > 0
      ? { attachments: attachments.map((a) => ({ id: a.id })) }
      : {}),
    ...(mediaRefs && mediaRefs.length > 0 ? { media_refs: mediaRefs } : {}),
    ...(expectedRecipientUid ? { expected_recipient_uid: expectedRecipientUid } : {}),
  };
  const hasNativeOnlyContext =
    (refs !== undefined && refs.length > 0) ||
    (mediaRefs !== undefined && mediaRefs.length > 0) ||
    Boolean(expectedRecipientUid);
  if (alias === "master" && !hasNativeOnlyContext) {
    const viaSocket = await sendMasterMessageViaSocket(alias, payload, operation);
    if (viaSocket !== null) {
      return unwrapPostJson<Record<string, unknown>>(viaSocket.status, `${viaSocket.status}`, viaSocket.body);
    }
  }
  return post<Record<string, unknown>>(
    `/api/threads/${encodeURIComponent(alias)}/messages`,
    payload,
    operation,
  );
};

/** `POST /api/chat/upload` — one retained chat attachment (CAD-1168).
 *  Operator-only multipart; returns the native daemon row or the hosted receipt. `signal`
 *  aborts only this upload's transport (a canceled row's late answer
 *  is ignored by its caller); it never deletes a retained blob. */
export const chatFileUpload = (
  file: File,
  signal?: AbortSignal,
  destination?: ChatFileDestination,
): Promise<ChatFileRow> => {
  if (signal?.aborted) return Promise.reject(new DOMException("upload canceled", "AbortError"));
  return usingPrivateOperation(undefined, (operation) => new Promise((resolve, reject) => {
    if (operation.signal.aborted) {
      reject(new DOMException("upload canceled", "AbortError"));
      return;
    }
    const form = new FormData();
    form.append("name", file.name);
    if (destination !== undefined) {
      form.append("conversation", destination.conversation);
      if ("install_id" in destination) {
        form.append("install_id", destination.install_id);
        if (destination.context_id !== undefined) form.append("context_id", destination.context_id);
      }
    }
    form.append("file", file, file.name);
    const xhr = new XMLHttpRequest();
    let settled = false;
    const onAbort = () => xhr.abort();
    operation.signal.addEventListener("abort", onAbort, { once: true });
    const detach = () => {
      operation.signal.removeEventListener("abort", onAbort);
      xhr.onload = null;
      xhr.onerror = null;
      xhr.onabort = null;
    };
    const settle = (done: () => void) => {
      if (settled) return;
      settled = true;
      detach();
      done();
    };
    xhr.open("POST", "/api/chat/upload");
    xhr.setRequestHeader("X-Cadence-Board", "1");
    for (const [key, value] of Object.entries(sessionHeaders())) xhr.setRequestHeader(key, value);
    xhr.onload = () => {
      const status = xhr.status;
      const statusText = xhr.statusText;
      const responseText = xhr.responseText;
      const stillCurrent = !operation.signal.aborted;
      let body: unknown = null;
      try {
        body = JSON.parse(responseText);
      } catch {
        body = null;
      }
      settle(() => {
        if (!stillCurrent) {
          reject(new DOMException("upload canceled", "AbortError"));
          return;
        }
        if (status >= 200 && status < 300) {
          try {
            resolve(decodeChatFileRow(body));
          } catch (error) {
            reject(error);
          }
          return;
        }
        if (status === 401) notifyPrivateSessionRequired(status, body, operation);
        const refusal = refusedUpload(body, status, statusText);
        reject(new ApiError(refusal.message, status, refusal.code === undefined ? undefined : { code: refusal.code }));
      });
    };
    xhr.onerror = () => {
      settle(() => reject(new ApiError("upload failed — connection lost", 0)));
    };
    xhr.onabort = () => {
      settle(() => reject(new DOMException("upload canceled", "AbortError")));
    };
    xhr.send(form);
  }), signal);
};
