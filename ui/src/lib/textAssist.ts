import { useSyncExternalStore } from "react";
import { onPrivateSessionReset, privateFetch, withPrivateOperation } from "./privateSession";
import { sessionHeaders } from "./sessionKey";
import type { TextAssistContext } from "../features/workspace-apps/screen/screenProtocol";

const PATH = "/api/text-assist";
const PURPOSES = ["chat", "whatsapp_reply", "summary", "content_draft"] as const;
/** `channels` is served by the room route and is never part of discovery. */
export type TextAssistPurpose = (typeof PURPOSES)[number] | "channels";
export type TextAssistCompletion = { request_id: string; completion: string };

type Input = {
  purpose: TextAssistPurpose;
  request_id: string;
  draft: string;
  context?: TextAssistContext | { kind: "whatsapp_thread"; provider: "linked" | "official"; conversation_id: string; message_revision: string };
  action_token?: string;
  selection_receipt?: string;
  locale: "en" | "zh-HK";
};

let optedIn = true;
let purposes: ReadonlySet<TextAssistPurpose> = new Set();
let contextVersion = 0;
let session = new AbortController();
let discovering = false;
let discovered = false;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) listener();
}

export function subscribeTextAssist(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function textAssistAvailable(purpose: TextAssistPurpose): boolean {
  return optedIn && purposes.has(purpose) && (purpose === "chat" || contextVersion === 3);
}

/** The room route answers its own capability, so Channels only needs the preference. */
export function textAssistOn(): boolean {
  return optedIn;
}

const preference = () => optedIn;
const off = () => false;
export function useTextAssistPreference(): boolean {
  return useSyncExternalStore(subscribeTextAssist, preference, off);
}

function resetDiscovery(): void {
  session.abort();
  session = new AbortController();
  purposes = new Set();
  contextVersion = 0;
  discovered = false;
}

/** Runs the one discovery request for this session; safe to call on every mount. */
export function ensureTextAssist(): void {
  if (!optedIn || discovering || discovered) return;
  discovering = true;
  const { signal } = session;
  void withPrivateOperation(async operation => {
    const response = await privateFetch(PATH, {
      headers: sessionHeaders(), credentials: "same-origin", cache: "no-store",
    }, operation);
    if (!response.ok) return;
    const value: unknown = await response.json();
    operation.assertCurrent();
    if (typeof value !== "object" || value === null || !("purposes" in value) || !Array.isArray(value.purposes)) return;
    if (value.purposes.some(purpose => !PURPOSES.includes(purpose))) return;
    contextVersion = "context_version" in value && value.context_version === 3 ? 3 : 0;
    purposes = new Set(value.purposes as TextAssistPurpose[]);
    discovered = true;
    notify();
  }, signal)
    .catch(() => {}) // An unavailable or older board leaves the editor unchanged.
    .finally(() => {
      if (session.signal === signal) discovering = false;
    });
}

export function setTextAssistPreference(value: boolean): void {
  if (optedIn === value) {
    if (value) ensureTextAssist();
    return;
  }
  optedIn = value;
  resetDiscovery();
  discovering = false;
  notify();
  if (value) ensureTextAssist();
}

onPrivateSessionReset(() => {
  resetDiscovery();
  discovering = false;
  notify();
  if (optedIn) ensureTextAssist();
});

/**
 * Channels posts to the room route: discovery never lists `channels`, and room
 * membership—not workspace membership—authorizes the suggestion.
 */
export async function requestRoomTextAssist(
  roomId: string,
  input: { request_id: string; draft: string; locale: "en" | "zh-HK" },
  signal: AbortSignal,
): Promise<TextAssistCompletion | null> {
  if (!optedIn || signal.aborted) return null;
  const epoch = session.signal;
  try {
    return await withPrivateOperation(async operation => {
      const response = await privateFetch(`/api/human-threads/rooms/${encodeURIComponent(roomId)}/assist`, {
        method: "POST", credentials: "same-origin", cache: "no-store",
        headers: { ...sessionHeaders(), "Content-Type": "application/json", "X-Cadence-Board": "1" },
        body: JSON.stringify({ request_id: input.request_id, draft: input.draft, locale: input.locale }),
        signal,
      }, operation);
      if (response.status !== 200 || epoch.aborted) return null;
      const value: unknown = await response.json();
      operation.assertCurrent();
      if (epoch.aborted || typeof value !== "object" || value === null || !("suggestion" in value)) return null;
      const { suggestion } = value;
      return typeof suggestion === "string" && suggestion.trim() && suggestion.length <= 2000
        ? { request_id: input.request_id, completion: suggestion }
        : null;
    }, epoch);
  } catch {
    return null;
  }
}

export async function requestTextAssist(input: Input, signal: AbortSignal): Promise<TextAssistCompletion | null> {
  if (!textAssistAvailable(input.purpose) || signal.aborted) return null;
  const epoch = session.signal;
  try {
    return await withPrivateOperation(async operation => {
      const response = await privateFetch(PATH, {
        method: "POST", credentials: "same-origin", cache: "no-store",
        headers: { ...sessionHeaders(), "Content-Type": "application/json", "X-Cadence-Board": "1" },
        body: JSON.stringify(input),
        signal,
      }, operation);
      if (response.status !== 200 || epoch.aborted) return null;
      const value: unknown = await response.json();
      operation.assertCurrent();
      if (epoch.aborted || typeof value !== "object" || value === null || !("request_id" in value) || value.request_id !== input.request_id || !("completion" in value) || typeof value.completion !== "string") return null;
      const { completion } = value;
      return completion.trim() && completion.length <= 2000 ? { request_id: input.request_id, completion } : null;
    }, epoch);
  } catch {
    return null;
  }
}
