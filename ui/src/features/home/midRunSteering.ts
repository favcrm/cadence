import type { ComposerSend } from "../app-shell/chat/Composer";

export type MidRunMode = "steer" | "queue" | "separate";

export interface QueuedSteeringItem {
  id: string;
  send: ComposerSend;
  createdAt: number;
}

export interface QuickChoiceOption {
  value: string;
  label: string;
  description?: string;
}

const MAX_QUICK_CHOICES = 12;

export function enqueueNextTurn(
  queue: readonly QueuedSteeringItem[],
  send: ComposerSend,
  id: string,
  createdAt: number,
): QueuedSteeringItem[] {
  return [...queue, { id, send, createdAt }];
}

/**
 * Take the next undispatched queued message once the active turn finishes.
 * Marking `dispatchedIds` prevents re-render effects from dispatching the same item twice.
 */
export function dequeueNextOnIdle(
  queue: readonly QueuedSteeringItem[],
  dispatchedIds: ReadonlySet<string>,
): { head: QueuedSteeringItem | null; rest: QueuedSteeringItem[] } {
  let idx = 0;
  while (idx < queue.length && dispatchedIds.has(queue[idx]!.id)) {
    idx += 1;
  }
  if (idx >= queue.length) {
    return { head: null, rest: [] };
  }
  return {
    head: queue[idx]!,
    rest: queue.slice(idx + 1),
  };
}

/**
 * Normalize optional quick-choice metadata (`string[]` or `{ label, value?, description? }[]`)
 * into deduplicated pick options while ignoring malformed entries.
 */
export function parseQuickChoices(raw: unknown): QuickChoiceOption[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: QuickChoiceOption[] = [];

  for (const item of raw) {
    if (out.length >= MAX_QUICK_CHOICES) break;
    if (typeof item === "string") {
      const value = item.trim();
      if (!value || seen.has(value)) continue;
      seen.add(value);
      out.push({ value, label: value });
      continue;
    }
    if (item && typeof item === "object" && !Array.isArray(item)) {
      const rec = item as Record<string, unknown>;
      const rawLabel = typeof rec.label === "string" ? rec.label.trim() : "";
      const rawValue = typeof rec.value === "string" ? rec.value.trim() : rawLabel;
      const value = rawValue || rawLabel;
      const label = rawLabel || value;
      if (!value || !label || seen.has(value)) continue;
      seen.add(value);
      const description =
        typeof rec.description === "string" && rec.description.trim()
          ? rec.description.trim()
          : undefined;
      out.push({ value, label, ...(description ? { description } : {}) });
    }
  }
  return out;
}
