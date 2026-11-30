/** CAD-2924: strict meeting_capture card parser (AOS-836 fixtures), MeetingCaptureCard lifecycle, live Transcript Canvas tab, Split with Minutes, + Cite in chat, and [MM:SS] jump highlights. */
export {};
declare function require(name: string): any;
declare const process: { cwd(): string; exit(code: number): never };

const readFixture = (name: string): any =>
  JSON.parse(
    require("fs").readFileSync(`${process.cwd()}/tests/fixtures/chat-cards/${name}.json`, "utf8"),
  );

function check(ok: boolean, what: string): void {
  if (!ok) throw new Error(`meetingCapture: ${what}`);
}

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`meetingCapture (${what}): expected ${e}, got ${a}`);
}

async function main() {
  const { Window } = require("happy-dom");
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
    "location",
    "history",
    "localStorage",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"]) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { act } = require("react") as typeof import("react");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { WriteGate } = require("../src/features/auth/WriteGate") as typeof import("../src/features/auth/WriteGate");
  const { parseMeetingCapture } = require("../src/features/home/chatCards") as typeof import("../src/features/home/chatCards");
  const { asEntry, isCardItem, threadItems } = require("../src/features/home/thread") as typeof import("../src/features/home/thread");
  const { MeetingCaptureCard } = require("../src/features/home/MeetingCaptureCard") as typeof import("../src/features/home/MeetingCaptureCard");
  const {
    jumpToTranscriptTimestamp,
    parseTimestampTokenMs,
    resetMeetingCaptureStore,
    setMeetingCaptureDeps,
  } = require("../src/features/home/meetingCaptureStore") as typeof import("../src/features/home/meetingCaptureStore");
  const {
    canvasSnapshot,
    openArtifact,
    resetCanvas,
  } = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const { askBody, askLabel } = require("../src/features/canvas/askRefs") as typeof import("../src/features/canvas/askRefs");
  const { composerDraftState } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  const TranscriptViewBody = require("../src/features/canvas/TranscriptViewBody").default as typeof import("../src/features/canvas/TranscriptViewBody").default;
  const mdMod = require("../src/ui/Md") as typeof import("../src/ui/Md");
  const Md = mdMod.default;

  const entryOf = (raw: Record<string, unknown>, seq = 1) => {
    const e = asEntry({ seq, ...raw });
    check(e !== null, "entry");
    return e!;
  };

  // 1. Strict parser checks against verbatim AOS-836 fixtures.
  const validFixture = readFixture("meeting-capture");
  equal(
    parseMeetingCapture(entryOf(validFixture)),
    {
      sessionId: "mc_7a91b2c3d4e5f60718293a4b",
      title: "Q4 Retail Launch Sync",
      language: "zh-HK",
    },
    "valid meeting_capture fixture",
  );
  const invalidFixtures = readFixture("meeting-capture-invalid") as { case: string; entry: Record<string, unknown> }[];
  for (const { case: name, entry } of invalidFixtures) {
    equal(parseMeetingCapture(entryOf(entry)), null, `rejects meeting_capture invalid fixture: ${name}`);
  }
  equal(
    parseMeetingCapture(entryOf({ ...validFixture, role: "operator" })),
    null,
    "rejects non-agent role",
  );

  // 2. Thread grouping treats meeting_capture as an in-turn card.
  const grouped = threadItems({
    exists: true,
    entries: [
      entryOf({ role: "operator", kind: "message", text: "Record Q4 launch sync", message: "m1" }, 1),
      entryOf({ ...validFixture, message: "m1" }, 2),
      entryOf({ role: "agent", kind: "turn_result", text: "Capture card ready.", message: "m1" }, 3),
    ],
    pending: [],
  });
  check(grouped.some((item) => item.type === "meeting_capture"), "threadItems yields meeting_capture");
  check(isCardItem({ type: "meeting_capture" }), "isCardItem includes meeting_capture");

  // 3. Card + Canvas lifecycle with mocked mic, chat-audio broker, and sendToMaster.
  resetCanvas("conv-meeting-1", "home:conv-meeting-1", "home");

  let micCallbacks: {
    onLevel?: (level: number) => void;
    onElapsedMs?: (elapsedMs: number) => void;
    onSegment: (chunk: { index: number; frames: number; durationMs: number; wavBytes: Uint8Array; base64: string }) => void;
  } | null = null;
  let pausedCalls = 0;
  let resumedCalls = 0;
  let chunk1Attempt = 0;
  let transcribeSuccessCount = 0;
  const sentMessages: { text: string; conversation?: string }[] = [];
  const quotePayloads: unknown[] = [];

  setMeetingCaptureDeps({
    startLiveMic: async (opts) => {
      micCallbacks = opts;
      return {
        startedAtIso: "2026-11-29T14:00:00Z",
        pause() {
          pausedCalls += 1;
        },
        resume() {
          resumedCalls += 1;
        },
        async finish() {
          opts.onSegment({
            index: 1,
            frames: 16000,
            durationMs: 10000,
            wavBytes: new Uint8Array([1, 2, 3]),
            base64: "AQID",
          });
          return { totalFrames: 32000, durationSeconds: 20 };
        },
        async abort() {},
      };
    },
    postJson: async (path, body) => {
      if (path === "/api/chat-audio/quote") {
        quotePayloads.push(body);
        return { ok: true, status: 200, body: { available: true, max_duration_seconds: 120, unavailable_reason: null } };
      }
      if (path === "/api/chat-audio/transcribe") {
        if (String(body.request_id).endsWith("_1")) {
          chunk1Attempt += 1;
          if (chunk1Attempt === 1) {
            return { ok: false, status: 429, body: { code: "rate_limited", error: "busy" } };
          }
          transcribeSuccessCount += 1;
          return {
            ok: true,
            status: 200,
            body: { text: "Alice owns the iOS release checklist by Friday.", duration_ms: 10000, repeated: false },
          };
        }
        transcribeSuccessCount += 1;
        return {
          ok: true,
          status: 200,
          body: { text: "Approved Q4 launch date for Dec 12.", duration_ms: 10000, repeated: false },
        };
      }
      return { ok: false, status: 404, body: { code: "not_found" } };
    },
    sendTranscript: async (text, conversation) => {
      sentMessages.push({ text, conversation });
      return { ok: true };
    },
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const waitUntil = async (ready: () => boolean, what: string) => {
    for (let i = 0; i < 64 && !ready(); i++) {
      await Promise.resolve();
    }
    // Drain one extra microtask turn after the awaited condition settles so store/DOM updates finish.
    await Promise.resolve();
    await Promise.resolve();
    check(ready(), what);
  };

  try {
    const validEntry = entryOf(validFixture, 10);
    const malformedEntry = entryOf({ ...validFixture, payload: { ...validFixture.payload, session_id: "bad" } }, 11);

    const renderView = async () => {
      const snap = canvasSnapshot();
      const trTab = snap.tabs.find((t) => t.transcript !== undefined);
      await act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(
              WriteGate.Provider,
              { value: null },
              React.createElement(
                "div",
                null,
                React.createElement(MeetingCaptureCard, { entry: validEntry }),
                React.createElement(MeetingCaptureCard, { entry: malformedEntry }),
                trTab?.transcript
                  ? React.createElement(TranscriptViewBody, {
                      tabId: trTab.id,
                      view: trTab.transcript,
                      composerKey: "home:conv-meeting-1",
                      sheet: false,
                      expanded: false,
                      canExpand: true,
                      onExpand: () => {},
                      onClose: () => {},
                    })
                  : null,
                React.createElement(Md, {
                  text: "Decision [00:00] and follow-up [00:10].",
                  onJumpTimestamp: (ms) => jumpToTranscriptTimestamp("mc_7a91b2c3d4e5f60718293a4b", ms),
                }),
              ),
            ),
          ),
        );
      });
    };

    await renderView();

    const cardEl = container.querySelector<HTMLElement>('.mc-card[data-session-id="mc_7a91b2c3d4e5f60718293a4b"]');
    check(cardEl !== null, "renders MeetingCaptureCard");
    check(container.querySelector('p.chatcard-line[data-kind="meeting_capture"]') !== null, "malformed falls back to text line");

    // Start recording
    const startBtn = cardEl!.querySelector<HTMLButtonElement>("[data-mc-start]");
    check(startBtn !== null, "Start button present");
    await act(async () => {
      startBtn!.click();
      await waitUntil(() => canvasSnapshot().open, "Start click opens Canvas");
    });
    equal(quotePayloads, [{ session_id: "mc_7a91b2c3d4e5f60718293a4b" }], "preflights /api/chat-audio/quote");

    const canvasAfterStart = canvasSnapshot();
    check(canvasAfterStart.open, "Canvas opens on Start recording");
    check(canvasAfterStart.active === "transcript:mc_7a91b2c3d4e5f60718293a4b", "Transcript tab focused");

    // Simulate elapsed time, + Decision marker, Pause / Resume, and segment 0 transcription
    await act(async () => {
      micCallbacks!.onElapsedMs?.(4000);
      micCallbacks!.onLevel?.(0.6);
    });
    await renderView();
    const markDecision = container.querySelector<HTMLButtonElement>("[data-mc-mark-decision]");
    check(markDecision !== null, "+ Decision button visible while recording");
    await act(async () => {
      markDecision!.click();
    });

    await act(async () => {
      micCallbacks!.onSegment({
        index: 0,
        frames: 16000,
        durationMs: 10000,
        wavBytes: new Uint8Array([4, 5, 6]),
        base64: "BAUG",
      });
      await waitUntil(() => transcribeSuccessCount >= 1, "Segment 0 transcription settles");
    });
    await renderView();

    // Pause and Resume
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-mc-pause]")!.click();
    });
    equal(pausedCalls, 1, "pause forwarded to mic handle");
    await renderView();
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-mc-resume]")!.click();
    });
    equal(resumedCalls, 1, "resume forwarded to mic handle");

    // Stop & draft -> segment 1 fails first (429), moves to ready so retry works
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-mc-stop]")!.click();
      await waitUntil(() => chunk1Attempt === 1, "Stop dispatches segment 1 failure");
    });
    await renderView();

    const retryCardBtn = container.querySelector<HTMLButtonElement>("[data-mc-retry-all]");
    check(retryCardBtn !== null, "Retry failed button shown on card after segment failure");

    // Transcript Canvas must contain the synced text AND the card must NOT contain transcript prose.
    const cardTextAfterChunk0 = container.querySelector('.mc-card[data-session-id="mc_7a91b2c3d4e5f60718293a4b"]')?.textContent ?? "";
    check(!cardTextAfterChunk0.includes("Approved Q4 launch date"), "MeetingCaptureCard never renders transcript text");

    const transcriptEl = container.querySelector<HTMLElement>("[data-transcript-view]");
    check(transcriptEl !== null, "TranscriptViewBody renders in Canvas");
    check(transcriptEl!.textContent?.includes("Approved Q4 launch date for Dec 12.") ?? false, "Transcript Canvas shows chunk 0 text");

    // Retry failed segment 1 inline inside Transcript Canvas
    const inlineRetry = transcriptEl!.querySelector<HTMLButtonElement>('[data-tr-retry="1"]');
    check(inlineRetry !== null, "Inline Retry button shown for failed chunk 1");
    await act(async () => {
      inlineRetry!.click();
      await waitUntil(() => transcribeSuccessCount >= 2, "Inline retry completes segment 1");
    });
    await renderView();
    check(
      container.querySelector("[data-transcript-view]")!.textContent?.includes("Alice owns the iOS release checklist by Friday.") ?? false,
      "Retried chunk 1 text renders",
    );

    // Filter by Decisions and keyword
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-tr-filter="decisions"]')!.click();
    });
    check(container.querySelectorAll("[data-chunk-index]").length === 1, "Decisions filter isolates marked chunk 0");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-tr-filter="all"]')!.click();
    });
    check(container.querySelectorAll("[data-chunk-index]").length === 2, "All filter restores both chunks");

    // + Cite in chat populates composer refs cleanly
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-tr-cite="1"]')!.click();
    });
    const refs = composerDraftState("home:conv-meeting-1").refs;
    equal(refs.length, 1, "Cite in chat adds 1 transcript ref");
    check(askLabel(refs[0]!).startsWith("[00:10]"), "askLabel formats transcript timestamp");
    const expanded = askBody("Check owner due date", refs);
    check(expanded.includes('From meeting transcript "Q4 Retail Launch Sync"') && expanded.includes("[00:10]"), "askBody expands transcript citation");

    // Draft minutes now that both chunks succeeded
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-mc-submit]")!.click();
      await waitUntil(() => sentMessages.length === 1, "Draft minutes sends transcript");
    });
    check(sentMessages.length === 1, "Draft minutes sends 1 consolidated message");
    check(
      sentMessages[0]!.text.includes("[00:00] Approved Q4 launch date for Dec 12.") &&
        sentMessages[0]!.text.includes("[00:10] Alice owns the iOS release checklist by Friday."),
      "Submitted transcript message preserves [MM:SS] lines",
    );

    // Pair with an md artifact tab and test Split with Minutes + clickable [MM:SS] jump highlight
    await act(async () => {
      openArtifact({ id: "art-min1", version: 1, kind: "md", title: "Meeting Minutes v1" });
    });
    await renderView();
    const splitBtn = container.querySelector<HTMLButtonElement>("[data-tr-split]");
    check(splitBtn !== null, "Split with Minutes button shown when md artifact is open");
    await act(async () => {
      splitBtn!.click();
    });
    equal(canvasSnapshot().layout.mode, "split", "Split with Minutes enters Canvas split layout");

    const headEl = container.querySelector<HTMLElement>("[data-transcript-view] > header.cv-head");
    check(headEl !== null && !headEl.classList.contains("cv-board-head"), "Transcript header uses canonical .cv-head");
    check(container.querySelector("[data-transcript-view] > header.cv-head > .cv-tr-badge") !== null, "Badge is direct child of .cv-head");
    check(container.querySelector("[data-transcript-view] > header.cv-head > .cv-title") !== null, "Title is direct child of .cv-head");

    const stableJump = (ms: number) => jumpToTranscriptTimestamp("mc_7a91b2c3d4e5f60718293a4b", ms);
    equal(
      mdMod.componentsFor(undefined, undefined, false, stableJump) === mdMod.componentsFor(undefined, undefined, false, stableJump),
      true,
      "componentsFor returns stable component map for identical onJumpTimestamp callback (prevents Split View mid-click remount)",
    );

    equal(parseTimestampTokenMs("00:10"), 10000, "parseTimestampTokenMs parses MM:SS");
    const jumpBtn = container.querySelector<HTMLButtonElement>('.md-ts-jump[data-ts-ms="10000"]');
    check(jumpBtn !== null, "Md renders clickable [00:10] jump button");
    await act(async () => {
      jumpBtn!.click();
    });
    await renderView();
    const row1 = container.querySelector<HTMLElement>('[data-chunk-index="1"]');
    equal(row1?.getAttribute("data-highlighted"), "true", "Jumping to [00:10] highlights chunk 1");
    console.log("meetingCapture checks passed");
  } finally {
    resetMeetingCaptureStore();
    resetCanvas();
    await act(async () => {
      root.unmount();
    });
    container.remove();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
