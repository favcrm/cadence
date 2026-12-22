import { slugifyHandle, type MentionCandidate } from "../mentions/mentions";
import type { HumanPerson, HumanPost, HumanRoomPage } from "./humanThreadsClient";

export interface PendingChannelPost {
  client_id: string;
  body: string;
  silent: boolean;
  attachmentIds: string[];
  created: number;
  status: "sending" | "failed";
  error?: string;
}

export interface LiveAgentView {
  id: string;
  alias: string;
  look?: string | null;
  state: "queued" | "working" | "streaming";
  text: string | null;
  step?: string;
  startedAt: number;
}

export const GROUP_WINDOW_MS = 3 * 60 * 1000;

export function toEpochMs(ts: number): number {
  return ts < 1e12 ? ts * 1000 : ts;
}

export function senderIdentityKey(sender: HumanPost["sender"]): string {
  if (sender.id) return `${sender.kind ?? "unknown"}:${sender.id}`;
  return `${sender.kind ?? "unknown"}:${sender.label.toLowerCase()}`;
}

export function mergePage(cur: HumanRoomPage | null, next: HumanRoomPage): HumanRoomPage {
  if (!cur || cur.room !== next.room || cur.scope_id !== next.scope_id || next.posts.length === 0) return next;
  const positions = new Map(cur.posts.map((post, index) => [post.id, index]));
  const shared = next.posts.find((post) => positions.has(post.id));
  if (!shared) return next;
  const prefix = cur.posts.slice(0, positions.get(shared.id));
  const posts = [...prefix, ...next.posts];
  const sameOldest = posts[0]?.id === cur.posts[0]?.id;
  return {
    ...next,
    before: sameOldest ? cur.before : next.before,
    more_before: sameOldest ? cur.more_before : next.more_before,
    posts,
  };
}

export function mergeOlder(cur: HumanRoomPage, older: HumanRoomPage): HumanRoomPage {
  const currentIds = new Set(cur.posts.map((post) => post.id));
  return {
    ...cur,
    before: older.before,
    more_before: older.more_before,
    posts: [...older.posts.filter((post) => !currentIds.has(post.id)), ...cur.posts],
  };
}

export function buildMentionCandidates({
  currentPage,
  myId,
  people,
  catalog,
  isDm,
}: {
  currentPage: HumanRoomPage | null;
  myId: string;
  people?: readonly HumanPerson[] | null;
  catalog: readonly { uid: string; alias: string }[];
  isDm: boolean;
}): MentionCandidate[] {
  if (!currentPage) return [];
  const out: MentionCandidate[] = [];
  const memberIds = new Set(currentPage.members.map((m) => `${m.kind}:${m.id}`));
  for (const m of currentPage.members) {
    if (m.kind === "human" && m.id === myId) continue;
    if (m.kind === "human") {
      const handle = slugifyHandle(m.label) || m.id;
      out.push({
        id: m.id,
        handle,
        label: m.label,
        kind: "human",
        active: true,
      });
    } else {
      out.push({
        id: m.id,
        handle: m.label,
        label: m.label,
        kind: "agent",
        active: true,
      });
    }
  }
  for (const p of people ?? []) {
    if (p.id === myId || memberIds.has(`human:${p.id}`)) continue;
    out.push({
      id: p.id,
      handle: slugifyHandle(p.name) || p.subject,
      label: p.name,
      kind: "human",
      active: false,
      unavailableReason: "Not in this channel",
    });
  }
  for (const a of catalog) {
    if (memberIds.has(`agent:${a.uid}`)) continue;
    out.push({
      id: a.uid,
      handle: a.alias,
      label: a.alias,
      kind: "agent",
      active: false,
      unavailableReason: isDm ? "Not available in 1:1 DMs" : "Not added to this channel",
    });
  }
  return out;
}
