/**
 * CAD-3096 units: pure helpers backing the unified chat auto-scroll hook —
 * sequence-based arrival counting, three-state jump pill resolution, and
 * scroll-anchor capture/restoration across history prepends.
 */
import { Window } from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import {
  AWAY_THRESHOLD,
  captureScrollAnchor,
  countSeqArrivals,
  resolveJumpPill,
  restoreScrollAnchor,
  useChatAutoScroll,
} from "../src/features/home/useChatAutoScroll";
import type { ThreadItem } from "../src/features/home/thread";

declare function require(name: string): unknown;
declare const process: { exit(code?: number): never };

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
}

function ok(cond: boolean, what: string): void {
  if (!cond) throw new Error(`failed: ${what}`);
}

const stored = (seq: number, type: "operator" | "answer" = "answer"): ThreadItem => ({
  type,
  key: `e${seq}`,
  entry: {
    seq,
    role: type === "operator" ? "operator" : "assistant",
    kind: type === "operator" ? "message" : "assistant_text",
    text: `row ${seq}`,
    message: `m${seq}`,
    created: null,
  },
});

const pending = (message: string): ThreadItem => ({
  type: "pending",
  key: `p-${message}`,
  pending: { message, text: "draft", state: "sent", at: 1 },
});

// ---- countSeqArrivals ----

equal(
  countSeqArrivals([stored(10, "operator"), stored(11, "answer")], 0),
  { arrivals: 2, maxSeq: 11 },
  "initial load counts stored sequences up to tail",
);

// Prepending older rows below seenSeq never counts as new arrivals.
equal(
  countSeqArrivals(
    [stored(4, "operator"), stored(5, "answer"), stored(10, "operator"), stored(11, "answer")],
    11,
  ),
  { arrivals: 0, maxSeq: 11 },
  "history prepend produces zero arrivals",
);

// Pending row retiring while two stored rows arrive counts +2 (not net +1).
equal(
  countSeqArrivals(
    [stored(10, "operator"), stored(11, "answer"), stored(12, "operator"), stored(13, "answer"), pending("m14")],
    11,
  ),
  { arrivals: 2, maxSeq: 13 },
  "pending trailing row ignored and stored arrivals counted accurately",
);

// ---- resolveJumpPill ----

equal(
  resolveJumpPill(true, 3, true, true, true),
  { show: false, kind: "idle" },
  "pinned hides jump pill even when streaming/unseen",
);

equal(
  resolveJumpPill(false, 2, true, true, true),
  { show: true, kind: "unseen" },
  "unseen arrivals win over streaming and idle",
);

equal(
  resolveJumpPill(false, 0, false, false, true),
  { show: true, kind: "streaming" },
  "active streaming while unpinned shows streaming pill",
);

equal(
  resolveJumpPill(false, 0, true, false, false),
  { show: true, kind: "streaming" },
  "same-row growth activity while unpinned shows streaming pill",
);

equal(
  resolveJumpPill(false, 0, false, true, false),
  { show: true, kind: "idle" },
  "scrolled away while idle shows idle jump pill",
);

equal(
  resolveJumpPill(false, 0, false, false, false),
  { show: false, kind: "idle" },
  "just unpinned within threshold and idle hides pill",
);

equal(
  resolveJumpPill(false, 2, true, true, true, 1),
  { show: true, kind: "action_required" },
  "pendingActions > 0 while unpinned takes top priority for jump pill",
);

equal(
  resolveJumpPill(true, 2, true, true, true, 2),
  { show: false, kind: "idle" },
  "pinned hides jump pill even when pendingActions > 0",
);

ok(AWAY_THRESHOLD === 160, "away threshold is 160px");

// ---- captureScrollAnchor / restoreScrollAnchor ----

{
  const win = new Window({ url: "http://localhost/" });
  const doc = win.document as unknown as Document;
  const scroller = doc.createElement("div") as unknown as HTMLElement;
  let scrollTop = 100;
  Object.defineProperty(scroller, "scrollTop", {
    get: () => scrollTop,
    set: (v: number) => { scrollTop = v; },
    configurable: true,
  });
  scroller.getBoundingClientRect = () => ({ top: 50, bottom: 450, left: 0, right: 400, width: 400, height: 400, x: 0, y: 50, toJSON: () => ({}) });

  const rowA = doc.createElement("li") as unknown as HTMLElement;
  rowA.dataset.itemKey = "e10";
  rowA.getBoundingClientRect = () => ({ top: 10, bottom: 40, left: 0, right: 400, width: 400, height: 30, x: 0, y: 10, toJSON: () => ({}) });

  const rowB = doc.createElement("li") as unknown as HTMLElement;
  rowB.dataset.itemKey = "e11";
  let rowBTop = 65; // 15px below scroller top (50)
  rowB.getBoundingClientRect = () => ({ top: rowBTop, bottom: rowBTop + 50, left: 0, right: 400, width: 400, height: 50, x: 0, y: rowBTop, toJSON: () => ({}) });

  scroller.appendChild(rowA as unknown as Node);
  scroller.appendChild(rowB as unknown as Node);

  const anchor = captureScrollAnchor(scroller);
  equal(anchor, { key: "e11", top: 15 }, "captures first row crossing scroller top");

  // Simulate prepending 240px of older rows above rowB
  rowBTop = 305;
  restoreScrollAnchor(scroller, anchor);
  equal(scrollTop, 340, "restores exact scrollTop delta so rowB remains 15px below scroller top");
}

// ---- useChatAutoScroll: shrink-clamp while pinned at bottom must NOT unpin ----
async function runHookChecks(): Promise<void> {
  const win = new Window({ url: "http://localhost/" });
  const prevGlobals = new Map<string, PropertyDescriptor | undefined>();
  const saveGlobal = (key: string, value: unknown) => {
    prevGlobals.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
  };
  for (const key of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "Event",
    "WheelEvent",
    "TouchEvent",
    "KeyboardEvent",
    "MutationObserver",
  ] as const) {
    saveGlobal(key, key === "window" ? win : win[key]);
  }
  let rafSeq = 0;
  let rafTime = 16;
  const rafQueue = new Map<number, FrameRequestCallback>();
  saveGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    const id = ++rafSeq;
    rafQueue.set(id, cb);
    return id;
  });
  saveGlobal("cancelAnimationFrame", (id: number) => {
    rafQueue.delete(id);
  });
  saveGlobal("IS_REACT_ACT_ENVIRONMENT", true);

  const flushFrames = () => {
    for (let pass = 0; pass < 8 && rafQueue.size > 0; pass++) {
      const batch = [...rafQueue.entries()];
      rafQueue.clear();
      rafTime += 16;
      for (const [, cb] of batch) cb(rafTime);
    }
  };

  try {
    const React = require("react") as typeof ReactModule;
    const { createRoot } = require("react-dom/client") as typeof ReactDomClient;

    let scrollHeight = 1000;
    const clientHeight = 500;
    let scrollTop = 0;

    function Harness({ items, pendingActions }: { items: readonly ThreadItem[]; pendingActions: number }) {
      const scrollRef = React.useRef<HTMLDivElement | null>(null);
      const contentRef = React.useRef<HTMLDivElement | null>(null);
      const ctrl = useChatAutoScroll({
        scrollRef,
        contentRef,
        items,
        resetKey: "shrink-test",
        streaming: false,
        pendingActions,
      });
      React.useLayoutEffect(() => {
        const el = scrollRef.current;
        if (!el) return;
        Object.defineProperty(el, "scrollHeight", { get: () => scrollHeight, configurable: true });
        Object.defineProperty(el, "clientHeight", { get: () => clientHeight, configurable: true });
        Object.defineProperty(el, "scrollTop", {
          get: () => scrollTop,
          set: (v: number) => {
            scrollTop = Math.max(0, Math.min(Math.max(0, scrollHeight - clientHeight), v));
          },
          configurable: true,
        });
      }, []);
      return React.createElement(
        "div",
        {
          ref: scrollRef,
          onScroll: ctrl.onScroll,
          "data-pill-show": String(ctrl.pill.show),
          "data-pill-kind": ctrl.pill.kind,
        },
        React.createElement("div", { ref: contentRef }, "content"),
      );
    }

    const hostEl = win.document.createElement("div");
    win.document.body.appendChild(hostEl);
    const host = hostEl as unknown as HTMLElement;
    const root = createRoot(host);
    const items1 = [stored(10, "operator"), stored(11, "answer")];
    await React.act(async () => {
      root.render(React.createElement(Harness, { items: items1, pendingActions: 0 }));
      flushFrames();
    });
    const scrollerDom = host.firstElementChild as unknown as HTMLElement;
    equal(scrollTop, 500, "initial mount lands at tail (1000 - 500)");

    // Simulate content shrinking from 1000px to 820px (clamping scrollTop from 500 -> 320)
    scrollHeight = 820;
    scrollTop = 320;
    await React.act(async () => {
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      flushFrames();
    });
    equal(scrollerDom.getAttribute("data-pill-show"), "false", "shrink-clamp at bottom stays pinned (no pill)");

    // Now simulate real user upward scroll away from tail (320 -> 50) while pendingActions=1
    scrollTop = 50;
    await React.act(async () => {
      root.render(React.createElement(Harness, { items: items1, pendingActions: 1 }));
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      flushFrames();
    });
    equal(scrollerDom.getAttribute("data-pill-show"), "true", "user scroll up unpins and shows pill");
    equal(scrollerDom.getAttribute("data-pill-kind"), "action_required", "pendingActions > 0 surfaces action_required pill");

    await React.act(async () => {
      root.unmount();
    });
  } finally {
    for (const [key, desc] of prevGlobals.entries()) {
      if (desc) Object.defineProperty(globalThis, key, desc);
      else delete (globalThis as Record<string, unknown>)[key];
    }
    win.close();
  }
}

runHookChecks().then(
  () => console.log("useChatAutoScroll.test.ts: all assertions passed"),
  (err) => {
    console.error(err);
    process.exit(1);
  },
);
