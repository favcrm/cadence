import type { HumanPost, HumanRoomEvent } from "../src/features/threads/humanThreadsClient";
import {
  parseAgentFailureEvent,
  resolveTimelineMentionStatuses,
  type TimelineStatusEntry,
} from "../src/features/threads/mentionStatus";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

function equal(actual: unknown, expected: unknown, msg: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${msg}: expected ${e}, got ${a}`);
}

const t = (key: string) => key;

function post(overrides: Partial<HumanPost> & { id: string; body: string; created: number }): HumanPost {
  return {
    read_cursor: `csc_${overrides.id}`,
    sender: { id: "h-me", label: "Chris", kind: "human" },
    silent: false,
    outcomes: [],
    ...overrides,
  };
}

function event(id: string, text: string, created: number): HumanRoomEvent {
  return { id, text, created };
}

// 1. Failure event parser maps known technical codes cleanly and ignores non-failure events
equal(
  parseAgentFailureEvent("@bookkeeper could not reply (dispatch_failed)"),
  { alias: "bookkeeper", code: "dispatch_failed", reasonKey: "couldn't reach agent session" },
  "parses dispatch_failed into readable reason key",
);
equal(
  parseAgentFailureEvent("@qa could not reply (turn_timeout)"),
  { alias: "qa", code: "turn_timeout", reasonKey: "timed out before replying" },
  "parses turn_timeout",
);
equal(
  parseAgentFailureEvent("@dev could not reply (custom_code)"),
  { alias: "dev", code: "custom_code", reasonKey: "could not reply" },
  "falls back safely for unknown failure codes",
);
equal(
  parseAgentFailureEvent("Chris added @bookkeeper"),
  null,
  "ignores non-failure channel audit events",
);

// 2. Option A: queued -> received tick when agent enters active working/streaming state or replies
{
  const items: TimelineStatusEntry[] = [
    {
      kind: "post",
      isAgent: false,
      post: post({
        id: "p1",
        body: "@bookkeeper @qa @chris please check",
        created: 100,
        outcomes: [
          { kind: "queued", handle: "@bookkeeper", label: "bookkeeper" },
          { kind: "queued", handle: "@qa", label: "qa" },
          { kind: "notified", handle: "@chris", label: "Chris" },
        ],
      }),
    },
  ];

  // Neither active yet -> both queued
  const initially = resolveTimelineMentionStatuses({
    items,
    activeAgentAliases: new Set(),
    myId: "h-me",
    t,
  });
  equal(
    initially.mentionStatusByPostId.get("p1")?.get("bookkeeper")?.state,
    "queued",
    "bookkeeper starts queued before agent accepts",
  );
  equal(
    initially.mentionStatusByPostId.get("p1")?.get("qa")?.state,
    "queued",
    "qa starts queued",
  );
  assert(
    initially.mentionStatusByPostId.get("p1")?.get("chris") === undefined,
    "human @notified mention stays plain without spinner or tick",
  );

  // bookkeeper becomes active (working/streaming) -> Option A flips bookkeeper to received immediately
  const activeRun = resolveTimelineMentionStatuses({
    items,
    activeAgentAliases: new Set(["bookkeeper"]),
    myId: "h-me",
    t,
  });
  equal(
    activeRun.mentionStatusByPostId.get("p1")?.get("bookkeeper")?.state,
    "received",
    "Option A flips bookkeeper badge to received as soon as agent becomes active",
  );
  equal(
    activeRun.mentionStatusByPostId.get("p1")?.get("qa")?.state,
    "queued",
    "qa remains queued while not yet active",
  );
}

// 3. Failure settlement marks badge failed (`!`) and exposes Retry only on unsettled latest failure by me
{
  const failedPrompt = "@bookkeeper check Q3 receipts";
  const items: TimelineStatusEntry[] = [
    {
      kind: "post",
      isAgent: false,
      post: post({
        id: "p-fail-1",
        body: failedPrompt,
        created: 100,
        outcomes: [{ kind: "queued", handle: "@bookkeeper", label: "bookkeeper" }],
      }),
    },
    {
      kind: "event",
      event: event("ev-fail-1", "@bookkeeper could not reply (dispatch_failed)", 102),
    },
  ];

  const unresolved = resolveTimelineMentionStatuses({
    items,
    activeAgentAliases: new Set(),
    myId: "h-me",
    t,
  });
  equal(
    unresolved.mentionStatusByPostId.get("p-fail-1")?.get("bookkeeper")?.state,
    "failed",
    "marks mention failed when settled by failure event",
  );
  equal(
    unresolved.retryBodyByEventId.get("ev-fail-1"),
    failedPrompt,
    "offers Retry with preceding user prompt body on unsettled failure",
  );

  // Once retried & answered, older failure event no longer offers Retry
  const resolved = resolveTimelineMentionStatuses({
    items: [
      ...items,
      {
        kind: "post",
        isAgent: false,
        post: post({
          id: "p-retry",
          body: failedPrompt,
          created: 110,
          outcomes: [{ kind: "queued", handle: "@bookkeeper", label: "bookkeeper" }],
        }),
      },
      {
        kind: "post",
        isAgent: true,
        post: post({
          id: "p-reply",
          sender: { id: "ag-bk", label: "bookkeeper", kind: "agent" },
          body: "Done!",
          created: 112,
        }),
      },
    ],
    activeAgentAliases: new Set(),
    myId: "h-me",
    t,
  });
  equal(
    resolved.retryBodyByEventId.get("ev-fail-1"),
    undefined,
    "retires old Retry action once a subsequent turn runs or answers",
  );
  equal(
    resolved.mentionStatusByPostId.get("p-fail-1")?.get("bookkeeper")?.state,
    "failed",
    "failed post preserves its failed badge status in history",
  );
  equal(
    resolved.mentionStatusByPostId.get("p-retry")?.get("bookkeeper")?.state,
    "received",
    "retried post shows received checkmark after agent replies",
  );
}

// 4. Superseded unanswered mention does not steal active state or spin forever
{
  const items: TimelineStatusEntry[] = [
    {
      kind: "post",
      isAgent: false,
      post: post({
        id: "p-old",
        body: "@bookkeeper first try",
        created: 100,
        outcomes: [{ kind: "queued", handle: "@bookkeeper", label: "bookkeeper" }],
      }),
    },
    {
      kind: "post",
      isAgent: false,
      post: post({
        id: "p-new",
        body: "@bookkeeper second try",
        created: 200,
        outcomes: [{ kind: "queued", handle: "@bookkeeper", label: "bookkeeper" }],
      }),
    },
  ];
  const res = resolveTimelineMentionStatuses({
    items,
    activeAgentAliases: new Set(["bookkeeper"]),
    myId: "h-me",
    t,
  });
  assert(
    res.mentionStatusByPostId.get("p-old")?.get("bookkeeper") === undefined,
    "superseded unanswered mention drops stale spinner instead of stealing active state",
  );
  equal(
    res.mentionStatusByPostId.get("p-new")?.get("bookkeeper")?.state,
    "received",
    "newer mention receives the active Option A tick",
  );
}

console.log("mentionStatus unit checks passed");
