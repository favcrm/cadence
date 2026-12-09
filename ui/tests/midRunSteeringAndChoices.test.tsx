import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type AnswerFormType from "../src/features/home/AnswerForm";
import type HomeComposerType from "../src/features/home/Composer";
import type { HomeNeed } from "../src/features/home/needs";
import type QuickChoiceChipsType from "../src/features/home/QuickChoiceChips";

declare function require(name: string): unknown;
declare const process: { exitCode?: number };
export {};

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(`midRunSteeringAndChoices: ${why}`);
}

type ModuleLoader = { prototype: { require: (this: unknown, id: string) => unknown } };

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLSelectElement",
    "HTMLTextAreaElement",
    "SVGElement",
    "navigator",
    "MutationObserver",
    "ResizeObserver",
    "Event",
    "MouseEvent",
    "KeyboardEvent",
    "PointerEvent",
    "location",
    "history",
    "sessionStorage",
    "localStorage",
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of [
    "addEventListener",
    "removeEventListener",
    "requestAnimationFrame",
    "cancelAnimationFrame",
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module") as ModuleLoader;
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, [id]);
  };

  const React = require("react") as typeof ReactNs;
  const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
  const { LocaleProvider, translateUiText } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const {
    dequeueNextOnIdle,
    enqueueNextTurn,
    parseQuickChoices,
  } = require("../src/features/home/midRunSteering") as typeof import("../src/features/home/midRunSteering");
  const { useQueuedTurnDispatcher } = require("../src/features/home/useMidRunQueue") as typeof import("../src/features/home/useMidRunQueue");
  const AssistantComposer = (require("../src/features/app-shell/chat/AssistantComposer") as { default: typeof import("../src/features/app-shell/chat/AssistantComposer").default }).default;
  const QuickChoiceChips = (require("../src/features/home/QuickChoiceChips") as { default: typeof QuickChoiceChipsType }).default;
  const AnswerForm = (require("../src/features/home/AnswerForm") as { default: typeof AnswerFormType }).default;
  const { WriteGate } = require("../src/features/auth/WriteGate") as typeof import("../src/features/auth/WriteGate");
  const { setComposerDraft } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  void (undefined as unknown as typeof HomeComposerType);

  // 1. Pure queue + auto-dispatch + quick choice normalization
  let queue = enqueueNextTurn([], { body: "First queued", refs: [] }, "q1", 100);
  queue = enqueueNextTurn(queue, { body: "Second queued", refs: [] }, "q2", 200);
  assert(queue.length === 2, "enqueueNextTurn appends items cleanly");

  const dispatched = new Set<string>();
  const first = dequeueNextOnIdle(queue, dispatched);
  assert(first.head?.id === "q1" && first.rest.length === 1, "dequeueNextOnIdle returns head q1");
  dispatched.add("q1");
  // Re-running with same original queue never re-dispatches q1
  const repeat = dequeueNextOnIdle(queue, dispatched);
  assert(repeat.head?.id === "q2" && repeat.rest.length === 0, "dispatchedIds skips duplicate q1 and takes q2");

  const normalized = parseQuickChoices([
    "Approve invoice",
    { label: "Hold payment", value: "hold_payment", description: "Wait for manager" },
    "Approve invoice",
    "",
    null,
  ]);
  assert(normalized.length === 2, "parseQuickChoices deduplicates and ignores empty entries");
  assert(normalized[1]?.value === "hold_payment" && normalized[1]?.description === "Wait for manager", "keeps value + description");

  // 2. Composer mid-run menu: Stop-only when empty, Steer now / Queue next / Separate task when typing
  const flush = async () => {
    for (let i = 0; i < 6; i++) {
      await React.act(async () => {
        await new Promise((r) => setTimeout(r, 0));
      });
    }
  };
  const clickEl = async (el: Element | null | undefined) => {
    assert(el, "expected element to click");
    await React.act(async () => {
      el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    await flush();
  };
  const setTextarea = async (el: HTMLTextAreaElement, val: string) => {
    await React.act(async () => {
      const desc = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
      desc?.set?.call(el, val);
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await flush();
  };

  const calls: string[] = [];
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  setComposerDraft("qa-midrun", "");
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(AssistantComposer, {
          density: "full",
          storeKey: "qa-midrun",
          block: null,
          onSend: () => {
            calls.push("normal");
          },
          stop: {
            onStop: () => {
              calls.push("stop");
            },
          },
          midRun: {
            queuedCount: 1,
            onClearQueue: () => calls.push("clear"),
            onSteerNow: (send) => {
              calls.push(`steer:${send.body}`);
            },
            onQueueNext: (send) => {
              calls.push(`queue:${send.body}`);
            },
            onSeparateTask: (send) => {
              calls.push(`separate:${send.body}`);
            },
          },
        }),
      ),
    );
  });
  await flush();

  assert(host.querySelector("[data-midrun-menu]") === null, "empty draft while running keeps Stop-only without mid-run menu");
  assert(host.querySelector("[data-midrun-queue-badge]")?.textContent?.includes("1 Queued for next turn"), "queued badge displays count");

  const textarea = host.querySelector<HTMLTextAreaElement>("textarea")!;
  await setTextarea(textarea, "Check Q4 margin instead");

  const menuWrap = host.querySelector("[data-midrun-menu]");
  assert(menuWrap !== null, "typing text while running switches send menu to mid-run options");
  const toggleBtn = menuWrap.querySelector<HTMLButtonElement>("button.app-chat-midrun-toggle");
  await clickEl(toggleBtn);

  const steerItem = menuWrap.querySelector<HTMLButtonElement>('[data-midrun-item="steer"]');
  const queueItem = menuWrap.querySelector<HTMLButtonElement>('[data-midrun-item="queue"]');
  const separateItem = menuWrap.querySelector<HTMLButtonElement>('[data-midrun-item="separate"]');
  assert(steerItem !== null && queueItem !== null && separateItem !== null, "dropdown lists all 3 modes");

  await clickEl(steerItem);
  assert(calls.includes("steer:Check Q4 margin instead"), "Steer now sends via onSteerNow");

  await setTextarea(textarea, "Draft summary later");
  await clickEl(host.querySelector<HTMLButtonElement>("[data-midrun-menu] button.app-chat-midrun-primary"));
  assert(calls.includes("steer:Draft summary later"), "primary button submits selected mid-run mode");

  await setTextarea(textarea, "Start separate audit");
  await clickEl(host.querySelector<HTMLButtonElement>("[data-midrun-menu] button.app-chat-midrun-toggle"));
  await clickEl(host.querySelector<HTMLButtonElement>('[data-midrun-menu] [data-midrun-item="separate"]'));
  assert(calls.includes("separate:Start separate audit"), "Separate task dispatches via onSeparateTask");

  // 3. QuickChoiceChips + AnswerForm free-text fallback
  const picked: string[] = [];
  (globalThis as unknown as { fetch: typeof fetch }).fetch = (async () =>
    new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "Content-Type": "application/json" } })) as typeof fetch;

  const sampleNeed = {
    key: "ans:CAD-1:rep-1",
    action: {
      type: "answer",
      issue: "CAD-1",
      report: "rep-1",
      options: ["Proceed with Option A", "Pause rollout"],
      impact: null,
      body: "Choose how to proceed",
    },
    title: "Confirm rollout step",
    summary: "Pick an option or reply with custom instructions",
  } as unknown as HomeNeed & { action: { type: "answer" } };

  await React.act(async () => {
    root.render(
      React.createElement(
        WriteGate.Provider,
        {
          value: null,
          children: React.createElement(
            LocaleProvider,
            null,
            React.createElement(
              "div",
              null,
              React.createElement(QuickChoiceChips, {
                choices: ["Ship now", { label: "Wait", description: "Ask team" }],
                onPick: (val) => picked.push(val),
              }),
              React.createElement(AnswerForm, {
                need: sampleNeed,
                readOnly: false,
                onDone: (ans) => picked.push(`form:${ans}`),
              }),
            ),
          ),
        },
      ),
    );
  });
  await flush();

  const chipGroups = host.querySelectorAll("[data-quick-choices]");
  assert(chipGroups.length === 2, "QuickChoiceChips renders both standalone and inside AnswerForm");
  const firstChip = chipGroups[0]!.querySelector<HTMLButtonElement>("button.quick-choice-chip")!;
  assert(firstChip.className.includes("min-h-[44px]"), "quick-choice button enforces >= 44px touch target class");
  await clickEl(firstChip);
  assert(picked[0] === "Ship now", "clicking QuickChoiceChips fires onPick with value");
  assert(host.querySelector('textarea[aria-label="your answer"]') !== null, "AnswerForm retains free-text fallback textarea");

  // 4. zh-TW translations
  assert(translateUiText("Steer now", "zh-TW") === "立即引導", "zh-TW Steer now");
  assert(translateUiText("Queue next", "zh-TW") === "排入下一輪", "zh-TW Queue next");
  assert(translateUiText("Separate task", "zh-TW") === "拆為獨立任務", "zh-TW Separate task");
  assert(translateUiText("Quick choices", "zh-TW") === "快速選項", "zh-TW Quick choices");

  // 5. Mounted useQueuedTurnDispatcher enforces strictly one item per completed turn across re-renders & stream lag
  let queueApi: ReturnType<typeof useQueuedTurnDispatcher> | null = null;
  const dispatchedBodies: string[] = [];
  let pendingResolve: (() => void) | null = null;
  let pendingReject: ((err: Error) => void) | null = null;
  let dispatchBehavior: "manual" | "reject" = "manual";

  function QueueHarness({
    busy,
    blocked = false,
    conversationKey = "conv-1",
    nonce = 0,
  }: {
    busy: boolean;
    blocked?: boolean;
    conversationKey?: string;
    nonce?: number;
  }) {
    const q = useQueuedTurnDispatcher({
      busy,
      blocked,
      conversationKey,
      onDispatch: (send) => {
        dispatchedBodies.push(send.body);
        if (dispatchBehavior === "reject") {
          return new Promise<void>((_, reject) => {
            pendingReject = reject;
          });
        }
        return new Promise<void>((resolve) => {
          pendingResolve = resolve;
        });
      },
    });
    queueApi = q;
    return React.createElement("div", { "data-nonce": String(nonce) }, `queued:${q.queuedCount}`);
  }

  const renderQueue = async (busy: boolean, nonce = 0, conversationKey = "conv-1") => {
    await React.act(async () => {
      root.render(React.createElement(QueueHarness, { busy, nonce, conversationKey }));
    });
    await flush();
  };

  const readCount = () => dispatchedBodies.length;
  const readText = () => host.textContent;

  await renderQueue(true, 1);
  await React.act(async () => {
    queueApi!.enqueue({ body: "first", refs: [] }, "id-1", 10);
    queueApi!.enqueue({ body: "second", refs: [] }, "id-2", 20);
  });
  await flush();
  assert(readText() === "queued:2" && readCount() === 0, "two queued items stay buffered while busy");

  // Turn completes -> dispatches ONLY first
  await renderQueue(false, 2);
  assert(readCount() === 1 && dispatchedBodies[0] === "first", "going idle dispatches only first queued item");
  assert(readText() === "queued:1", "second queued item remains queued");

  // Re-render while first send promise is still in flight -> must NOT drain second
  await renderQueue(false, 3);
  assert(readCount() === 1 && readText() === "queued:1", "re-render during in-flight send never drains second item");

  // Resolve send promise before stream lag flips busy=true -> awaiting_turn_start still blocks second item
  await React.act(async () => {
    pendingResolve?.();
    pendingResolve = null;
  });
  await flush();
  await renderQueue(false, 4);
  assert(
    readCount() === 1 && readText() === "queued:1",
    "awaiting_turn_start prevents back-to-back drain while busy stays false due to stream lag",
  );

  // Stream catches up (busy: true -> false) -> second item dispatches once
  await renderQueue(true, 5);
  assert(readCount() === 1, "entering busy releases latch without dispatching early");
  await renderQueue(false, 6);
  assert(
    readCount() === 2 && dispatchedBodies[1] === "second" && readText() === "queued:0",
    "second item dispatches cleanly after turn 1 completes",
  );
  // Finish second turn dispatch + stream cycle so phase returns to idle cleanly
  await React.act(async () => {
    pendingResolve?.();
    pendingResolve = null;
  });
  await flush();
  await renderQueue(true, 61);
  await renderQueue(false, 62);

  // clear() resets queue + dispatchedIds so identical ids could never jam & clear empties count
  await renderQueue(true, 7);
  await React.act(async () => {
    queueApi!.enqueue({ body: "will-clear", refs: [] }, "id-3", 30);
  });
  await flush();
  assert(readText() === "queued:1", "queued before clear");
  await React.act(async () => {
    queueApi!.clear();
  });
  await flush();
  await renderQueue(false, 8);
  assert(readText() === "queued:0" && readCount() === 2, "clear empties queue and dispatches nothing on idle");

  // Rejected dispatch resets latch cleanly without wedging subsequent queued items
  dispatchBehavior = "reject";
  await renderQueue(true, 9);
  await React.act(async () => {
    queueApi!.enqueue({ body: "flaky-send", refs: [] }, "id-4", 40);
  });
  await flush();
  await renderQueue(false, 10);
  assert(readCount() === 3 && dispatchedBodies[2] === "flaky-send", "dispatches flaky-send when idle");
  await React.act(async () => {
    pendingReject?.(new Error("network down"));
    pendingReject = null;
  });
  await flush();

  dispatchBehavior = "manual";
  await React.act(async () => {
    queueApi!.enqueue({ body: "after-error", refs: [] }, "id-5", 50);
  });
  await flush();
  assert(
    readCount() === 4 && dispatchedBodies[3] === "after-error",
    "rejected dispatch resets latch so subsequent queued turn still works",
  );

  root.unmount();
  host.remove();
  win.close();
  console.log("midRunSteeringAndChoices.test.tsx: ALL PASSED");
}

main().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
