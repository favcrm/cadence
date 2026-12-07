/**
 * CAD-3096 units: pure helpers backing the unified chat auto-scroll hook —
 * sequence-based arrival counting, three-state jump pill resolution, and
 * scroll-anchor capture/restoration across history prepends.
 */
import { Window } from "happy-dom";
import {
  AWAY_THRESHOLD,
  captureScrollAnchor,
  countSeqArrivals,
  resolveJumpPill,
  restoreScrollAnchor,
} from "../src/features/home/useChatAutoScroll";
import type { ThreadItem } from "../src/features/home/thread";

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

console.log("useChatAutoScroll.test.ts: all assertions passed");
