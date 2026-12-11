import type * as HappyDOM from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDOM from "react-dom/client";
import type * as Locale from "../src/lib/locale";
import type * as Preview from "../src/features/app-shell/chat/conversationPreview";
import type * as ThreadViewModule from "../src/features/home/ThreadView";
import type * as SmoothedPreviewModule from "../src/features/app-shell/chat/useSmoothedPreview";
import type { ThreadItem } from "../src/features/home/thread";

declare function require<T>(name: string): T;
declare const process: { exit(code?: number): never };

const { Window } = require<typeof HappyDOM>("happy-dom");
const win = new Window({ url: "http://localhost/" });
for (const key of [
  "window",
  "document",
  "navigator",
  "Node",
  "Element",
  "HTMLElement",
  "HTMLButtonElement",
  "MutationObserver",
  "MouseEvent",
  "Event",
  "getComputedStyle",
  "localStorage",
  "sessionStorage",
] as const) {
  if ((win as any)[key] !== undefined) {
    Object.defineProperty(globalThis, key, {
      value: key === "window" ? win : (win as any)[key],
      configurable: true,
      writable: true,
    });
  }
}

Object.defineProperty(win, "matchMedia", {
  value: () => ({
    matches: false,
    media: "",
    addEventListener: () => {},
    removeEventListener: () => {},
  }),
  configurable: true,
});

const frameQueue: Array<{ id: number; cb: (ts: number) => void }> = [];
let nextFrameId = 1;
let frameClock = 0;
Object.defineProperty(globalThis, "requestAnimationFrame", {
  value: (cb: (ts: number) => void) => {
    const id = nextFrameId++;
    frameQueue.push({ id, cb });
    return id;
  },
  configurable: true,
  writable: true,
});
Object.defineProperty(globalThis, "cancelAnimationFrame", {
  value: (id: number) => {
    const idx = frameQueue.findIndex((item) => item.id === id);
    if (idx >= 0) frameQueue.splice(idx, 1);
  },
  configurable: true,
  writable: true,
});
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

const loader = require<{ prototype: { require: (this: unknown, id: string) => unknown } }>("module");
const originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react" || id === "remark-gfm") return { HugeiconsIcon: () => null };
  if (id === "react-markdown") {
    return {
      __esModule: true,
      default: ({ children }: { children?: string }) => React.createElement("p", null, children ?? ""),
    };
  }
  return originalRequire.call(this, id);
};

const React = require<typeof ReactModule>("react");
const { createRoot } = require<typeof ReactDOM>("react-dom/client");
const { LocaleProvider } = require<typeof Locale>("../src/lib/locale");
const { setConversationPreview } = require<typeof Preview>("../src/features/app-shell/chat/conversationPreview");
const { ThreadItemView, ThreadTurn } = require<typeof ThreadViewModule>("../src/features/home/ThreadView");
const Conversation = require<any>("../src/features/app-shell/chat/Conversation").default;
const { useSmoothedPreview } = require<typeof SmoothedPreviewModule>("../src/features/app-shell/chat/useSmoothedPreview");
loader.prototype.require = originalRequire;

function ok(cond: boolean, msg: string): void {
  if (!cond) throw new Error(`assertion failed: ${msg}`);
}

const flushFrames = async (steps: number, dtMs = 16) => {
  for (let i = 0; i < steps && frameQueue.length > 0; i += 1) {
    const batch = frameQueue.splice(0, frameQueue.length);
    frameClock += dtMs;
    await React.act(async () => {
      for (const item of batch) item.cb(frameClock);
    });
  }
};

async function main() {
  // 1. Continuous useSmoothedPreview reveal without losing momentum on rapid appends
  {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    function PreviewHarness({ text, active }: { text: string | null; active: boolean }) {
      const shown = useSmoothedPreview(text, active);
      return React.createElement("div", { "data-shown": shown ?? "" });
    }

    await React.act(async () => {
      root.render(React.createElement(PreviewHarness, { text: "First batch of streaming words ", active: true }));
    });
    const activeFramesBeforeAppend = frameQueue.length;
    ok(activeFramesBeforeAppend === 1, "starts single rAF loop");
    const firstFrameId = frameQueue[0]!.id;

    // Rapidly append second & third token chunk while first rAF frame is still queued:
    await React.act(async () => {
      root.render(React.createElement(PreviewHarness, { text: "First batch of streaming words and second chunk ", active: true }));
      root.render(React.createElement(PreviewHarness, { text: "First batch of streaming words and second chunk and third chunk!", active: true }));
    });
    ok(frameQueue.length === 1 && frameQueue[0]!.id === firstFrameId, "rapid appends reuse active rAF loop without cancelling/restarting");

    await flushFrames(80, 16);
    const div = host.querySelector("[data-shown]");
    ok(
      div?.getAttribute("data-shown") === "First batch of streaming words and second chunk and third chunk!",
      `converges to full latest target (${div?.getAttribute("data-shown")})`,
    );

    // Divergent/redacted text snaps immediately:
    await React.act(async () => {
      root.render(React.createElement(PreviewHarness, { text: "[redacted]", active: true }));
    });
    ok(host.querySelector("[data-shown]")?.getAttribute("data-shown") === "[redacted]", "divergent prefix snaps immediately");

    await React.act(async () => root.unmount());
    host.remove();
  }

  // 2. TurnTrace phase transition from Working -> Finished while answer prose streams
  {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const convId = "conv-ergo";
    setConversationPreview(convId, null);

    const traceItems: ThreadItem[] = [
      {
        type: "tools",
        key: "t1",
        entries: [
          { seq: 1, role: "agent", kind: "tool_call", text: "search_web({\"query\":\"q4\"})", created: "2026-12-11T10:00:00Z" },
          { seq: 2, role: "agent", kind: "tool_result", text: "{\"hits\":3}", created: "2026-12-11T10:00:01Z" },
        ],
      },
    ];

    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(ThreadTurn, {
            items: traceItems,
            running: true,
            previewConversation: convId,
          }),
        ),
      );
    });
    const traceEl = () => host.querySelector('[data-kind="turn-trace"]');
    ok(traceEl()?.hasAttribute("data-running") === true, "shows running trace before prose starts");
    ok(!traceEl()?.hasAttribute("data-writing"), "not in writing state yet");

    await React.act(async () => {
      setConversationPreview(convId, "Here is the Q4 summary from search results.");
    });
    await flushFrames(10, 16);
    ok(traceEl()?.hasAttribute("data-writing") === true, "transitions TurnTrace to writing milestone when preview streams");
    ok(traceEl()?.hasAttribute("data-running") === false, "stops Working spinner once prose streams");
    ok(host.querySelector('[data-streaming-phase="writing"]')?.textContent?.trim() === "Writing response…", "renders writing phase kicker");

    setConversationPreview(convId, null);
    await React.act(async () => root.unmount());
    host.remove();
  }

  // 3. Operator prompt actions: Copy, Edit & resend, Re-run, readOnly & turnBusy guards
  {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    const reused: Array<{ text: string; refs?: unknown[] }> = [];
    const rerun: Array<{ text: string; refs?: unknown[] }> = [];
    const opItem: ThreadItem = {
      type: "operator",
      key: "e5",
      entry: {
        seq: 5,
        role: "operator",
        kind: "message",
        text: "Draft Q4 campaign plan",
        created: "2026-12-11T10:01:00Z",
        payload: { refs: [{ kind: "issue", id: "CAD-3189" }] },
      },
    };

    const renderOp = (opts: { readOnly: boolean; turnBusy: boolean }) =>
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ThreadItemView, {
          item: opItem,
          readOnly: opts.readOnly,
          turnBusy: opts.turnBusy,
          onRetry: () => {},
          onDiscard: () => {},
          onReusePrompt: (text, refs) => reused.push({ text, refs }),
          onRerunPrompt: (text, refs) => rerun.push({ text, refs }),
        }),
      );

    await React.act(async () => {
      root.render(renderOp({ readOnly: false, turnBusy: false }));
    });
    ok(host.querySelector("[data-user-turn-actions]") !== null, "renders operator action strip");
    ok(host.querySelector("[data-user-copy]") !== null, "renders Copy control");
    const editBtn = host.querySelector("[data-user-edit]") as HTMLButtonElement | null;
    const rerunBtn = host.querySelector("[data-user-rerun]") as HTMLButtonElement | null;
    if (!editBtn || !rerunBtn || rerunBtn.disabled !== false) {
      throw new Error("assertion failed: renders Edit & resend and enabled Re-run");
    }

    await React.act(async () => {
      editBtn.dispatchEvent(new win.MouseEvent("click", { bubbles: true }) as unknown as MouseEvent);
      rerunBtn.dispatchEvent(new win.MouseEvent("click", { bubbles: true }) as unknown as MouseEvent);
    });
    ok(reused.length === 1 && reused[0]?.text === "Draft Q4 campaign plan" && reused[0]?.refs?.length === 1, "Edit & resend passes prompt text and refs");
    ok(rerun.length === 1 && rerun[0]?.text === "Draft Q4 campaign plan" && rerun[0]?.refs?.length === 1, "Re-run passes prompt text and refs");

    // turnBusy disables Re-run while keeping Edit & resend available
    await React.act(async () => {
      root.render(renderOp({ readOnly: false, turnBusy: true }));
    });
    const busyRerun = host.querySelector("[data-user-rerun]") as HTMLButtonElement | null;
    ok(busyRerun?.disabled === true, "turnBusy disables Re-run");

    // readOnly without callbacks still renders Copy while hiding Edit & resend and Re-run
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(ThreadItemView, {
            item: opItem,
            readOnly: true,
            onRetry: () => {},
            onDiscard: () => {},
          }),
        ),
      );
    });
    ok(host.querySelector("[data-user-copy]") !== null, "readOnly without callbacks preserves Copy");
    ok(host.querySelector("[data-user-edit]") === null && host.querySelector("[data-user-rerun]") === null, "readOnly hides mutating controls");

    // Conversation Home wiring with readOnly=true also preserves Copy and hides Edit/Re-run
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(Conversation, {
            mode: { kind: "home" },
            items: [opItem],
            readOnly: true,
            liveAfter: Number.MAX_SAFE_INTEGER,
            legacyTranscript: false,
            onOpenIssue: () => {},
            onRetry: () => {},
            onDiscard: () => {},
          }),
        ),
      );
    });
    ok(host.querySelector("[data-user-copy]") !== null, "Conversation readOnly wiring preserves Copy");
    ok(host.querySelector("[data-user-edit]") === null && host.querySelector("[data-user-rerun]") === null, "Conversation readOnly wiring hides Edit/Re-run");

    // Form-answer bubbles (isFormAnswer(refs) === true) omit operator action strip
    const formItem: ThreadItem = {
      type: "operator",
      key: "e6",
      entry: {
        seq: 6,
        role: "operator",
        kind: "message",
        text: "Approved budget\n\nA2UI action: {\"submit\":true}",
        created: "2026-12-11T10:02:00Z",
        payload: { refs: [{ kind: "surface", id: "form-budget" }] },
      },
      formUnbound: true,
    };
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(ThreadItemView, {
            item: formItem,
            readOnly: false,
            onRetry: () => {},
            onDiscard: () => {},
            onReusePrompt: () => {},
            onRerunPrompt: () => {},
          }),
        ),
      );
    });
    ok(host.querySelector("[data-user-turn-actions]") === null, "form-answer bubbles exclude user turn action strip");

    await React.act(async () => root.unmount());
    host.remove();
  }

  console.log("threadTurnErgonomics: OK");
  process.exit(0);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
