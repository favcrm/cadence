import type { MemberAssistantMemoryHistoryEntry } from "../../lib/api";
import { diffCounts, lineDiff, type DiffLine } from "../wiki/diff";

export interface MemorySaveConflict {
  target: string;
  serverText: string;
  serverSha: string;
  draftText: string;
  serverAuthor: string | null;
  serverAt: string | null;
}

const PREVIEW_LINE_LIMIT = 16;
const ASSISTANT_ACTOR_RE = /^(?:assistant(?::|\/|$)|assistants\/|agent(?::|\/))/i;

export function findReplacementEntries(
  history: readonly MemberAssistantMemoryHistoryEntry[],
  dismissedIds: ReadonlySet<string>,
): MemberAssistantMemoryHistoryEntry[] {
  return history.filter(
    (entry) =>
      !entry.undone_by &&
      entry.op !== "undo" &&
      ASSISTANT_ACTOR_RE.test(entry.actor) &&
      entry.added.length > 0 &&
      entry.removed.length > 0 &&
      !dismissedIds.has(entry.id),
  );
}

export function summarizeMemoryConflict(
  serverText: string,
  draftText: string,
): { added: number; removed: number; previewLines: DiffLine[]; truncated: boolean } {
  const all = lineDiff(serverText, draftText);
  const { added, removed } = diffCounts(all);
  const focused = all.filter((line, idx) => {
    if (line.kind !== "ctx") return true;
    const prevChanged = idx > 0 && all[idx - 1].kind !== "ctx";
    const nextChanged = idx + 1 < all.length && all[idx + 1].kind !== "ctx";
    return prevChanged || nextChanged;
  });
  return {
    added,
    removed,
    previewLines: focused.slice(0, PREVIEW_LINE_LIMIT),
    truncated: focused.length > PREVIEW_LINE_LIMIT,
  };
}
