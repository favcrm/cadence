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
    "PointerEvent",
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

runHookChecks()
  .then(runEdgeCaseChecks)
  .then(
    () => console.log("useChatAutoScroll.test.ts: all assertions passed"),
    (err) => {
      console.error(err);
      process.exit(1);
    },
  );

// ---- useChatAutoScroll: hydration gap, hidden/stalled glide, mid-glide slack, user unpin ----
async function runEdgeCaseChecks(): Promise<void> {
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
    "PointerEvent",
    "KeyboardEvent",
    "MutationObserver",
  ] as const) {
    saveGlobal(key, key === "window" ? win : win[key]);
  }
  // Track optional active ResizeObserver callback so scrollbar-drag checks can fire resize growth directly.
  let roCallback: (() => void) | null = null;
  saveGlobal(
    "ResizeObserver",
    class MockResizeObserver {
      private cb: () => void;
      constructor(cb: () => void) {
        this.cb = cb;
      }
      observe(): void {
        roCallback = this.cb;
      }
      unobserve(): void {}
      disconnect(): void {
        if (roCallback === this.cb) roCallback = null;
      }
    },
  );

  let hiddenFlag = false;
  let visibilityStateValue: DocumentVisibilityState = "visible";
  Object.defineProperty(win.document, "hidden", {
    get: () => hiddenFlag,
    configurable: true,
  });
  Object.defineProperty(win.document, "visibilityState", {
    get: () => visibilityStateValue,
    configurable: true,
  });

  let nowMs = 0;
  let timerSeq = 0;
  const timers = new Map<number, { runAt: number; fn: (...args: unknown[]) => void; args: unknown[] }>();
  saveGlobal("setTimeout", (fn: (...args: unknown[]) => void, delay = 0, ...args: unknown[]) => {
    const id = ++timerSeq;
    timers.set(id, { runAt: nowMs + Math.max(0, delay), fn, args });
    return id as unknown as ReturnType<typeof setTimeout>;
  });
  saveGlobal("clearTimeout", (id: ReturnType<typeof setTimeout> | undefined) => {
    if (id !== undefined) timers.delete(id as unknown as number);
  });

  const advanceTimers = (ms: number) => {
    const target = nowMs + ms;
    while (true) {
      let nextId: number | null = null;
      let nextAt = target + 1;
      for (const [id, entry] of timers.entries()) {
        if (entry.runAt <= target && entry.runAt < nextAt) {
          nextAt = entry.runAt;
          nextId = id;
        }
      }
      if (nextId === null) break;
      const entry = timers.get(nextId);
      timers.delete(nextId);
      nowMs = nextAt;
      if (entry) entry.fn(...entry.args);
    }
    nowMs = target;
  };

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

  const flushFrames = (maxPasses = 40) => {
    for (let pass = 0; pass < maxPasses && rafQueue.size > 0; pass++) {
      const batch = [...rafQueue.entries()];
      rafQueue.clear();
      rafTime += 16;
      for (const [, cb] of batch) cb(rafTime);
    }
  };
  const stepOneFrame = () => {
    const batch = [...rafQueue.entries()];
    rafQueue.clear();
    rafTime += 16;
    for (const [, cb] of batch) cb(rafTime);
  };

  try {
    const React = require("react") as typeof ReactModule;
    const { createRoot } = require("react-dom/client") as typeof ReactDomClient;

    let scrollHeight = 1000;
    const clientHeight = 500;
    let scrollTop = 0;
    let latestCtrl: ReturnType<typeof useChatAutoScroll> | null = null;

    function EdgeHarness({
      items,
      streaming = false,
      resetKey = "edge-test",
    }: {
      items: readonly ThreadItem[];
      streaming?: boolean;
      resetKey?: string;
    }) {
      const scrollRef = React.useRef<HTMLDivElement | null>(null);
      const contentRef = React.useRef<HTMLDivElement | null>(null);
      const ctrl = useChatAutoScroll({
        scrollRef,
        contentRef,
        items,
        resetKey,
        streaming,
      });
      latestCtrl = ctrl;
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

    const baseItems = [stored(10, "operator"), stored(11, "answer")];
    await React.act(async () => {
      root.render(React.createElement(EdgeHarness, { items: baseItems }));
      flushFrames();
    });
    const scrollerDom = host.firstElementChild as unknown as HTMLElement;
    const contentDom = scrollerDom.firstElementChild as unknown as HTMLElement;
    equal(scrollTop, 500, "edge setup: initial mount lands at tail (1000 - 500)");

    // 1. Post-hydration async DOM growth (+427px) when ResizeObserver does not fire.
    const asyncCard = win.document.createElement("div") as unknown as HTMLElement;
    asyncCard.textContent = "Async hydrated card";
    scrollHeight = 1427;
    await React.act(async () => {
      contentDom.appendChild(asyncCard as unknown as Node);
      await win.happyDOM.whenAsyncComplete();
      advanceTimers(70);
      flushFrames();
    });
    equal(scrollTop, 927, "1. post-hydration async DOM growth re-pins to tail (1427 - 500)");
    equal(scrollerDom.getAttribute("data-pill-show"), "false", "1. stays pinned without showing jump pill");

    // 2. visibilitychange -> visible while pinned with 427px gap snaps back to tail.
    hiddenFlag = true;
    visibilityStateValue = "hidden";
    scrollHeight = 1854;
    await React.act(async () => {
      hiddenFlag = false;
      visibilityStateValue = "visible";
      win.document.dispatchEvent(new win.Event("visibilitychange"));
      flushFrames();
    });
    equal(scrollTop, 1354, "2. visibilitychange -> visible recovers 427px hydration gap");

    // 3. Send (engage()) while scrolled up 427px in a hidden tab jumps immediately to tail.
    scrollTop = 927;
    await React.act(async () => {
      const wheelUp = new win.Event("wheel", { bubbles: true });
      Object.defineProperty(wheelUp, "deltaY", { value: -50 });
      scrollerDom.dispatchEvent(wheelUp as unknown as Event);
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      advanceTimers(10);
    });
    hiddenFlag = true;
    visibilityStateValue = "hidden";
    const itemsWithUser = [...baseItems, stored(12, "operator")];
    await React.act(async () => {
      latestCtrl?.engage();
      advanceTimers(5);
    });
    equal(scrollTop, 1354, "3a. engage() while document is hidden jumps immediately to tail");
    await React.act(async () => {
      scrollHeight = 2000;
      root.render(React.createElement(EdgeHarness, { items: itemsWithUser }));
      advanceTimers(5);
    });
    equal(scrollTop, 1500, "3b. subsequent item arrival after hidden send keeps following tail");

    // 4. Send (engage()) while scrolled up 427px with stalled rAF (queued frames never tick).
    hiddenFlag = false;
    visibilityStateValue = "visible";
    scrollTop = 1073; // 427px above 1500
    await React.act(async () => {
      const wheelUp = new win.Event("wheel", { bubbles: true });
      Object.defineProperty(wheelUp, "deltaY", { value: -50 });
      scrollerDom.dispatchEvent(wheelUp as unknown as Event);
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      flushFrames();
    });
    equal(scrollerDom.getAttribute("data-pill-show"), "true", "4. wheel up shows jump pill before send");

    await React.act(async () => {
      latestCtrl?.engage();
      // Do NOT run flushFrames() — simulate throttled/paused rAF! Advance watchdog timer instead.
      advanceTimers(130);
    });
    equal(scrollTop, 1500, "4a. stalled rAF watchdog snaps scrolled-up engage() to tail");

    // Confirm glideRafRef was cleared cleanly so subsequent items still auto-follow.
    const itemsReply = [...itemsWithUser, stored(13, "answer")];
    await React.act(async () => {
      scrollHeight = 2250;
      root.render(React.createElement(EdgeHarness, { items: itemsReply }));
      flushFrames();
    });
    equal(scrollTop, 1750, "4b. subsequent items arrival after watchdog recovery keeps following tail");

    // 5. Normal visible-tab engage() while 427px up finishes to gap === 0 even if scroll fires inside TAIL_SLACK (<= 48px).
    scrollTop = 1323; // 427px gap
    await React.act(async () => {
      const wheelUp = new win.Event("wheel", { bubbles: true });
      Object.defineProperty(wheelUp, "deltaY", { value: -50 });
      scrollerDom.dispatchEvent(wheelUp as unknown as Event);
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      flushFrames();
    });
    await React.act(async () => {
      latestCtrl?.engage();
      // Step until within TAIL_SLACK (48px) and dispatch a mid-glide scroll event with ignoreScroll cleared.
      for (let i = 0; i < 6 && 1750 - scrollTop > 40; i++) {
        stepOneFrame();
      }
      advanceTimers(90); // release ignoreScrollRef via IGNORE_CLEAR_MS
      scrollTop = 1710; // gap = 40px (inside 48px TAIL_SLACK, downward from 1323)
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      flushFrames();
    });
    equal(scrollTop, 1750, "5. mid-glide scroll inside 48px slack does NOT abort glide early (gap === 0)");

    // 6. User wheel-up cancels an active glide + watchdog and is NOT yanked back by DOM mutations or new arrivals.
    scrollTop = 1200;
    await React.act(async () => {
      const wheelUp = new win.Event("wheel", { bubbles: true });
      Object.defineProperty(wheelUp, "deltaY", { value: -50 });
      scrollerDom.dispatchEvent(wheelUp as unknown as Event);
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      flushFrames();
    });
    await React.act(async () => {
      latestCtrl?.jumpToLatest();
      stepOneFrame();
      // User scrolls back up mid-glide.
      scrollTop = 1000;
      const wheelUp = new win.Event("wheel", { bubbles: true });
      Object.defineProperty(wheelUp, "deltaY", { value: -80 });
      scrollerDom.dispatchEvent(wheelUp as unknown as Event);
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      // Async DOM mutation + watchdog window + new message arrival must NOT yank user down.
      const extraCard = win.document.createElement("div") as unknown as HTMLElement;
      extraCard.textContent = "Incoming while reading history";
      scrollHeight = 2600;
      contentDom.appendChild(extraCard as unknown as Node);
      await win.happyDOM.whenAsyncComplete();
      advanceTimers(200);
      root.render(React.createElement(EdgeHarness, { items: [...itemsReply, stored(14, "answer")] }));
      flushFrames();
    });
    equal(scrollTop, 1000, "6a. user scroll-up cancels glide + watchdog and stays at 1000px");
    equal(scrollerDom.getAttribute("data-pill-show"), "true", "6b. jump pill remains visible after new arrival");

    // 7. Gentle upward wheel (-2px) and upward scroll inside 48px TAIL_SLACK unpin cleanly and stay unpinned while streaming.
    await React.act(async () => {
      latestCtrl?.jumpToLatest();
      flushFrames();
    });
    equal(scrollTop, 2100, "7 setup: pinned at 2600 - 500");
    await React.act(async () => {
      const gentleWheel = new win.Event("wheel", { bubbles: true });
      Object.defineProperty(gentleWheel, "deltaY", { value: -2 });
      scrollerDom.dispatchEvent(gentleWheel as unknown as Event);
      scrollTop = 2075; // 25px up (inside 48px TAIL_SLACK!)
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      // Even with streaming growth, viewport must stay unpinned at 2075 with pill visible!
      scrollHeight = 2780;
      root.render(React.createElement(EdgeHarness, { items: [...itemsReply, stored(14, "answer")], streaming: true }));
      flushFrames();
    });
    equal(scrollTop, 2075, "7a. gentle upward wheel inside TAIL_SLACK stays unpinned at 2075 during streaming");
    equal(scrollerDom.getAttribute("data-pill-show"), "true", "7b. jump pill shown while unpinned in streaming mode");

    // 8. Slow incremental touch drag (5px x 4 = 20px) unpins once cumulative upward pull exceeds 8px.
    await React.act(async () => {
      latestCtrl?.jumpToLatest();
      flushFrames();
    });
    equal(scrollTop, 2280, "8 setup: pinned at 2780 - 500");
    await React.act(async () => {
      const ts = new win.Event("touchstart", { bubbles: true });
      Object.defineProperty(ts, "touches", { value: [{ clientY: 300 }] });
      scrollerDom.dispatchEvent(ts as unknown as Event);
      for (const y of [305, 310, 315]) {
        const tm = new win.Event("touchmove", { bubbles: true });
        Object.defineProperty(tm, "touches", { value: [{ clientY: y }] });
        scrollerDom.dispatchEvent(tm as unknown as Event);
      }
      flushFrames();
    });
    equal(scrollerDom.getAttribute("data-pill-show"), "true", "8. slow cumulative touch pull > 8px unpins streaming tail");

    // 9. Upward scroll immediately after programmatic scrollTop write (before rAF ignore clear) unpins cleanly.
    await React.act(async () => {
      latestCtrl?.jumpToLatest();
      flushFrames();
    });
    await React.act(async () => {
      scrollHeight = 2950;
      root.render(React.createElement(EdgeHarness, { items: [...itemsReply, stored(15, "answer")], streaming: true }));
      // Programmatic jump just ran; user immediately drags scrollbar up BEFORE rAF clears ignore lock:
      scrollTop = 1900;
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      flushFrames();
    });
    equal(scrollTop, 1900, "9a. upward scroll right after programmatic write is not swallowed");
    equal(scrollerDom.getAttribute("data-pill-show"), "true", "9b. value-matched ignore lock unpins cleanly");

    // 10. Scrollbar thumb drag (pointerdown on track): suppresses ResizeObserver tail snap while dragging and unpins on upward drag.
    await React.act(async () => {
      latestCtrl?.jumpToLatest();
      flushFrames();
    });
    equal(scrollTop, 2450, "10 setup: pinned at 2950 - 500");
    await React.act(async () => {
      const pd = new win.Event("pointerdown", { bubbles: true });
      Object.defineProperty(pd, "target", { value: scrollerDom });
      scrollerDom.dispatchEvent(pd as unknown as Event);
      // Stream grows while thumb is held down: RO snap must be suppressed (pointerScrollingRef).
      scrollHeight = 3150;
      roCallback?.();
      flushFrames();
    });
    equal(scrollTop, 2450, "10a. pointerdown on scrollbar track suppresses ResizeObserver programmatic snap");
    await React.act(async () => {
      // User drags thumb upward and releases:
      scrollTop = 2420; // inside 48px slack
      scrollerDom.dispatchEvent(new win.Event("scroll") as unknown as Event);
      win.dispatchEvent(new win.Event("pointerup"));
      flushFrames();
    });
    equal(scrollTop, 2420, "10b. upward drag while holding scrollbar unpins inside TAIL_SLACK");
    equal(scrollerDom.getAttribute("data-pill-show"), "true", "10c. jump pill shown after scrollbar drag unpin");

    // 11. Empty thread (items = []): ResizeObserver growth keeps scrollTop at 0 so Day-0 cards stay visible;
    //     once a thread item arrives, tail snapping resumes cleanly.
    scrollTop = 0;
    scrollHeight = 1100;
    await React.act(async () => {
      root.render(React.createElement(EdgeHarness, { items: [], resetKey: "empty-day0-test" }));
      roCallback?.();
      flushFrames();
    });
    equal(scrollTop, 0, "11a. empty thread stays scrolled to top (0) on Day-0 resize growth");
    await React.act(async () => {
      root.render(React.createElement(EdgeHarness, { items: [stored(10, "operator")], resetKey: "empty-day0-test" }));
      flushFrames();
    });
    equal(scrollTop, 600, "11b. thread snaps to tail once first item arrives");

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
