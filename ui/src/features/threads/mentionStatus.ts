import type { HumanPost, HumanRoomEvent } from "./humanThreadsClient";

export type MentionBadgeState = "queued" | "received" | "failed";

export interface MentionBadgeStatus {
  state: MentionBadgeState;
  label: string;
}

export interface ParsedAgentFailure {
  alias: string;
  code: string;
  reasonKey: string;
}

export type TimelineStatusEntry =
  | { kind: "post"; post: HumanPost; isAgent: boolean }
  | { kind: "event"; event: HumanRoomEvent };

const AGENT_FAILURE_EVENT = /^@([A-Za-z0-9][A-Za-z0-9_-]{0,63}) could not reply \(([^)]+)\)$/;

const FAILURE_REASON_BY_CODE: Record<string, string> = {
  dispatch_failed: "couldn't reach agent session",
  turn_timeout: "timed out before replying",
  turn_failed: "hit an error while replying",
  empty: "returned an empty reply",
  waiting_for_person: "paused waiting for input",
};

/** Strip a leading `@` from a channel sender/member label without mutating case. */
export function cleanAgentAlias(label: string): string {
  const trimmed = label.trim();
  return trimmed.startsWith("@") ? trimmed.slice(1) : trimmed;
}

/** Parse server `@agent could not reply (<code>)` room events into human-friendly copy keys. */
export function parseAgentFailureEvent(text: string): ParsedAgentFailure | null {
  const match = AGENT_FAILURE_EVENT.exec(text.trim());
  if (!match) return null;
  const alias = match[1]!;
  const code = match[2]!;
  const reasonKey = FAILURE_REASON_BY_CODE[code] ?? "could not reply";
  return { alias, code, reasonKey };
}

function hasQueuedOutcome(post: HumanPost, lowerAlias: string): boolean {
  return post.outcomes.some(
    (o) => o.kind === "queued" && cleanAgentAlias(o.handle).toLowerCase() === lowerAlias,
  );
}

/**
 * Resolve Option A inline mention badge status (`queued` spinner -> `received` tick as soon as the agent
 * accepts/starts working or posts a reply, or `failed` `!` when settled by a failure event) and identify
 * unsettled failed prompts eligible for a one-click Retry button.
 */
export function resolveTimelineMentionStatuses(input: {
  items: readonly TimelineStatusEntry[];
  activeAgentAliases: ReadonlySet<string>;
  myId: string;
  t: (key: string) => string;
}): {
  mentionStatusByPostId: ReadonlyMap<string, ReadonlyMap<string, MentionBadgeStatus>>;
  retryBodyByEventId: ReadonlyMap<string, string>;
} {
  const { items, activeAgentAliases, myId, t } = input;
  const mentionStatusByPostId = new Map<string, Map<string, MentionBadgeStatus>>();
  const retryBodyByEventId = new Map<string, string>();
  const parsedEvents = items.map((item) =>
    item.kind === "event" ? parseAgentFailureEvent(item.event.text) : null,
  );

  for (let i = 0; i < items.length; i += 1) {
    const entry = items[i]!;
    if (entry.kind !== "post") continue;
    const queuedOutcomes = entry.post.outcomes.filter((o) => o.kind === "queued");
    if (queuedOutcomes.length === 0) continue;

    const perPost = new Map<string, MentionBadgeStatus>();
    for (const outcome of queuedOutcomes) {
      const alias = cleanAgentAlias(outcome.handle);
      const lower = alias.toLowerCase();
      let resolution: "answered" | "failed" | "superseded" | null = null;
      let failedCode: string | null = null;

      for (let j = i + 1; j < items.length; j += 1) {
        const next = items[j]!;
        if (next.kind === "post") {
          if (next.isAgent && cleanAgentAlias(next.post.sender.label).toLowerCase() === lower) {
            resolution = "answered";
            break;
          }
          if (hasQueuedOutcome(next.post, lower)) {
            resolution = "superseded";
            break;
          }
        } else {
          const parsed = parsedEvents[j];
          if (parsed && parsed.alias.toLowerCase() === lower) {
            resolution = "failed";
            failedCode = parsed.code;
            break;
          }
        }
      }

      if (resolution === "answered") {
        perPost.set(lower, {
          state: "received",
          label: t("Received by @{alias}").replace("{alias}", alias),
        });
      } else if (resolution === "failed") {
        perPost.set(lower, {
          state: "failed",
          label: `${t("Could not reply")} (${failedCode ?? "failed"})`,
        });
      } else if (resolution !== "superseded") {
        // Option A: once the agent transitions from queued into active working/streaming state,
        // mark the badge received (`✓`) immediately while the streaming reply renders below.
        if (activeAgentAliases.has(lower)) {
          perPost.set(lower, {
            state: "received",
            label: t("Received by @{alias}").replace("{alias}", alias),
          });
        } else {
          perPost.set(lower, {
            state: "queued",
            label: t("Queued for @{alias}").replace("{alias}", alias),
          });
        }
      }
    }
    if (perPost.size > 0) mentionStatusByPostId.set(entry.post.id, perPost);
  }

  for (let i = 0; i < items.length; i += 1) {
    const entry = items[i]!;
    const parsed = parsedEvents[i];
    if (entry.kind !== "event" || !parsed) continue;
    const lower = parsed.alias.toLowerCase();

    let sourcePost: HumanPost | null = null;
    for (let j = i - 1; j >= 0; j -= 1) {
      const prev = items[j]!;
      if (prev.kind === "event") {
        if (parsedEvents[j]?.alias.toLowerCase() === lower) break;
        continue;
      }
      if (prev.isAgent && cleanAgentAlias(prev.post.sender.label).toLowerCase() === lower) break;
      if (hasQueuedOutcome(prev.post, lower)) {
        sourcePost = prev.post;
        break;
      }
    }
    if (!sourcePost || sourcePost.sender.id !== myId || !sourcePost.body.trim()) continue;

    let supersededAfterFailure = false;
    for (let j = i + 1; j < items.length; j += 1) {
      const next = items[j]!;
      if (next.kind === "event") {
        if (parsedEvents[j]?.alias.toLowerCase() === lower) {
          supersededAfterFailure = true;
          break;
        }
      } else if (
        (next.isAgent && cleanAgentAlias(next.post.sender.label).toLowerCase() === lower) ||
        hasQueuedOutcome(next.post, lower)
      ) {
        supersededAfterFailure = true;
        break;
      }
    }
    if (!supersededAfterFailure && !activeAgentAliases.has(lower)) {
      retryBodyByEventId.set(entry.event.id, sourcePost.body);
    }
  }

  return { mentionStatusByPostId, retryBodyByEventId };
}
