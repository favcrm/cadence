/** CAD-2924: MeetingCaptureCard lifecycle, linked transcript/minutes tabs, and citation navigation. */
import type CanvasDrawerComponent from "../src/features/canvas/CanvasDrawer";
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
    extractMinutesMarkers,
    jumpToTranscriptTimestamp,
    parseTimestampTokenMs,
    resetMeetingCaptureStore,
    setMeetingCaptureDeps,
    setMeetingLanguage,
    syncMinutesMarkers,
    toggleMeetingRowMarker,
  } = require("../src/features/home/meetingCaptureStore") as typeof import("../src/features/home/meetingCaptureStore");
  const {
    canvasSnapshot,
    feedCanvas,
    focusTab,
    openArtifact,
    openTranscriptView,
    resetCanvas,
  } = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const { askBody, askLabel } = require("../src/features/canvas/askRefs") as typeof import("../src/features/canvas/askRefs");
  const { composerDraftState } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  const CanvasDrawer = require("../src/features/canvas/CanvasDrawer").default as typeof CanvasDrawerComponent;
  const mdMod = require("../src/ui/Md") as typeof import("../src/ui/Md");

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
  const transcribePayloads: Record<string, unknown>[] = [];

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
        transcribePayloads.push(body);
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

  const previousFetch = globalThis.fetch;
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.startsWith("/api/artifacts/art-unrelated/")) {
      return new Response("# Unrelated notes\n\n```text\nSession: mc_7a91b2c3d4e5f60718293a4b\n```\n\n<!--\nSession: mc_other\n-->\n\n[00:10]", { headers: { "Content-Type": "text/markdown" } });
    }
    if (url.startsWith("/api/artifacts/art-min1/")) {
      return new Response("# Meeting Minutes v1\nSession: mc_7a91b2c3d4e5f60718293a4b\n## Executive Summary\n[00:10]\n\n## Discussion Notes\n- Launch timeline reviewed [00:00]", { headers: { "Content-Type": "text/markdown" } });
    }
    throw new Error(`Unexpected fixture request: ${url}`);
  };
  try {
    const validEntry = entryOf(validFixture, 10);
    const malformedEntry = entryOf({ ...validFixture, payload: { ...validFixture.payload, session_id: "bad" } }, 11);

    win.happyDOM.setWindowSize({ width: 1440, height: 900 });
    await act(async () => {
      feedCanvas({ conversation: "conv-meeting-1", surface: "home", composerKey: "home:conv-meeting-1", cards: [], working: null, turn: null });
    });
    const renderView = async () => {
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
                React.createElement(CanvasDrawer),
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
    check(container.querySelector("[data-tr-live-tail]") !== null, "Live listening tail row renders while recording");
    const firstTranscribe = transcribePayloads[0];
    equal(firstTranscribe?.language, "zh-HK", "zh-HK session sends language hint");
    equal(firstTranscribe?.output_script, "zh-Hant-HK", "zh-HK session sends output_script zh-Hant-HK");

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
    await renderView();
    check(container.querySelector("[data-tr-live-tail]") === null, "Live listening tail row hides after submit");
    check(sentMessages.length === 1, "Draft minutes sends 1 consolidated message");
    check(
      sentMessages[0]!.text.includes("[00:00] Approved Q4 launch date for Dec 12.") &&
        sentMessages[0]!.text.includes("[00:10] Alice owns the iOS release checklist by Friday."),
      "Submitted transcript message preserves [MM:SS] lines",
    );

    const headEl = container.querySelector<HTMLElement>("[data-transcript-view] > header.cv-head");
    check(headEl !== null && !headEl.classList.contains("cv-board-head"), "Transcript header uses canonical .cv-head");
    check(container.querySelector("[data-transcript-view] > header.cv-head > .cv-tr-badge") !== null, "Badge is direct child of .cv-head");
    check(container.querySelector("[data-transcript-view] > header.cv-head > .cv-title") !== null, "Title is direct child of .cv-head");

    // Linked minutes open in their own tab; the transcript remains available.
    const transcriptTab = canvasSnapshot().tabs.find((tab) => tab.transcript);
    check(transcriptTab !== undefined, "Transcript has a Canvas tab");
    await act(async () => { openArtifact({ id: "art-unrelated", version: 1, kind: "md", title: "Unrelated notes" }); });
    check(container.querySelector(".md-ts-jump") === null, "Session lines in code fences and comments do not link unrelated Markdown");
    await act(async () => { openArtifact({ id: "art-min1", version: 1, kind: "md", title: "Meeting Minutes v1" }); });
    await act(async () => { openTranscriptView({ sessionId: "mc_other", title: "Unrelated meeting" }); });
    const selectMinutesMenu = async () => {
      const menu = container.querySelector<HTMLButtonElement>('.cv-tabactions [aria-label="More actions"]');
      if (!menu) return undefined;
      await act(async () => { menu.click(); });
      return [...container.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((item) => item.textContent === "Open Minutes");
    };
    check(await selectMinutesMenu() === undefined, "Other meeting cannot open unrelated minutes");
    await act(async () => { focusTab(transcriptTab!.id); });
    const minutesBtn = await selectMinutesMenu();
    check(minutesBtn !== undefined, "Open Minutes is available when this meeting's Markdown tab exists");
    await act(async () => { minutesBtn!.click(); });
    await act(async () => { await new Promise<void>((resolve) => requestAnimationFrame(() => resolve())); });
    equal(document.activeElement?.textContent, "Meeting Minutes v1", "Opening minutes moves focus to its selected tab");
    const afterMinutes = canvasSnapshot();
    equal(afterMinutes.tabs.find((tab) => tab.id === afterMinutes.active)?.title, "Meeting Minutes v1", "Open Minutes focuses the minutes tab");
    check(afterMinutes.tabs.some((tab) => tab.id === transcriptTab!.id), "Opening minutes leaves the transcript tab available");

    const stableJump = (ms: number) => jumpToTranscriptTimestamp("mc_7a91b2c3d4e5f60718293a4b", ms);
    equal(
      mdMod.componentsFor(undefined, undefined, false, stableJump) === mdMod.componentsFor(undefined, undefined, false, stableJump),
      true,
      "componentsFor returns a stable component map for identical onJumpTimestamp callbacks",
    );

    equal(parseTimestampTokenMs("00:10"), 10000, "parseTimestampTokenMs parses MM:SS");
    const minutesDoc = container.querySelector<HTMLElement>('[data-minutes-doc="true"]');
    check(minutesDoc !== null, "Minutes markdown renders with data-minutes-doc");
    check(
      (minutesDoc!.querySelector(".cv-min-meta")?.textContent ?? "").includes("mc_7a91b2c3d4e5f60718293a4b"),
      "Minutes metadata bar displays Session id",
    );
    equal(
      [...minutesDoc!.querySelectorAll<HTMLButtonElement>(".cv-min-nav .cv-min-jump")].map((b) => b.textContent),
      ["Executive Summary", "Discussion Notes"],
      "Minutes section jump nav lists H2 headings",
    );
    check(
      ![...minutesDoc!.querySelectorAll("p")].some((p) => p.textContent?.trim() === "Session: mc_7a91b2c3d4e5f60718293a4b"),
      "Duplicate raw Session paragraph is omitted from minutes body",
    );
    const artOpenTranscript = container.querySelector<HTMLButtonElement>("[data-art-open-transcript]");
    check(artOpenTranscript !== null, "Open Transcript toolbar button shows for linked minutes");
    await act(async () => {
      artOpenTranscript!.click();
    });
    equal(canvasSnapshot().active, transcriptTab!.id, "Open Transcript focuses the linked transcript tab");
    await act(async () => { focusTab("art-min1"); });
    await renderView();
    const jumpBtn = container.querySelector<HTMLButtonElement>('.md-ts-jump[data-ts-ms="10000"]');
    check(jumpBtn !== null, "Md renders clickable [00:10] jump button");
    await act(async () => { focusTab("transcript:mc_other"); focusTab("art-min1"); });
    await act(async () => {
      const timestamp = container.querySelector<HTMLButtonElement>('.md-ts-jump[data-ts-ms="10000"]')!;
      timestamp.focus();
      timestamp.click();
    });
    await act(async () => { await new Promise<void>((resolve) => requestAnimationFrame(() => resolve())); });
    equal(document.activeElement?.getAttribute("aria-selected"), "true", "Timestamp moves focus to the selected transcript tab");
    await renderView();
    const row1 = container.querySelector<HTMLElement>('[data-chunk-index="1"]');
    equal(container.querySelector("[data-transcript-view]")?.getAttribute("data-session-id"), "mc_7a91b2c3d4e5f60718293a4b", "Timestamp opens the linked transcript, not the previously active meeting");
    equal(row1?.getAttribute("data-highlighted"), "true", "Jumping to [00:10] highlights chunk 1");

    // Auto-sync markers from drafted EN and zh-HK Meeting Minutes artifacts
    const enExtracted = extractMinutesMarkers([
      "# Meeting Minutes v1 — Q4 Retail Launch Sync",
      "Session: mc_7a91b2c3d4e5f60718293a4b",
      "## Executive Summary",
      "- Ignored summary timestamp [00:00]",
      "## Key Decisions",
      "- Launch Dec 12 [00:00] and confirm Dec 12 [00:00]",
      "## Action Items",
      "| Alice | Ship checklist | Fri | [00:10] |",
      "## To Confirm",
      "- Open question [00:10]",
    ].join("\n"));
    equal(
      enExtracted,
      {
        sessionId: "mc_7a91b2c3d4e5f60718293a4b",
        markers: [
          { kind: "decision", offsetMs: 0 },
          { kind: "action", offsetMs: 10_000 },
        ],
      },
      "extractMinutesMarkers parses EN headings and ignores Summary/To Confirm",
    );

    const zhExtracted = extractMinutesMarkers([
      "# 會議紀錄 v1",
      "## 決議",
      "- 確定推出日期 [00:00]",
      "## 行動項目",
      "| Alice | 整理清單 | 星期五 | [00:10] |",
      "## 待確認",
      "- 預算上限 [00:10]",
    ].join("\n"));
    equal(
      zhExtracted,
      {
        sessionId: null,
        markers: [
          { kind: "decision", offsetMs: 0 },
          { kind: "action", offsetMs: 10_000 },
        ],
      },
      "extractMinutesMarkers supports zh-HK headings",
    );

    // Mismatched session ID is ignored; matching session ID syncs action marker at [00:10] while keeping manual decision at [00:00]
    let syncRes = 0;
    await act(async () => {
      syncRes = syncMinutesMarkers("mc_7a91b2c3d4e5f60718293a4b", "Session: mc_other\n## Key Decisions\n- Nope [00:10]");
    });
    equal(syncRes, 0, "syncMinutesMarkers ignores mismatched mc_ session id");
    await act(async () => {
      syncRes = syncMinutesMarkers(
        "mc_7a91b2c3d4e5f60718293a4b",
        "Session: mc_7a91b2c3d4e5f60718293a4b\n## Key Decisions\n- Launch Dec 12 [00:00]\n## Action Items\n| Alice | Ship | Fri | [00:10] |",
      );
    });
    equal(syncRes, 1, "syncMinutesMarkers adds non-duplicate minutes marker");
    await act(async () => {
      syncRes = syncMinutesMarkers(
        "mc_7a91b2c3d4e5f60718293a4b",
        "Session: mc_7a91b2c3d4e5f60718293a4b\n## Key Decisions\n- Launch Dec 12 [00:00]\n## Action Items\n| Alice | Ship | Fri | [00:10] |",
      );
    });
    equal(syncRes, 0, "syncMinutesMarkers is idempotent");
    // Viewing an unrelated markdown document must not wipe existing minutes markers
    await act(async () => {
      syncRes = syncMinutesMarkers("mc_7a91b2c3d4e5f60718293a4b", "# Unrelated Design Doc\nJust prose.");
    });
    equal(syncRes, 0, "unrelated markdown does not wipe existing minutes markers");

    await renderView();
    check(
      container.querySelector('[data-tr-filter="decisions"]')?.textContent === "Decisions (1)" &&
        container.querySelector('[data-tr-filter="actions"]')?.textContent === "Actions (1)",
      "Filter chips show counts when markers are synced",
    );
    check(
      container.querySelectorAll('[data-chunk-index="0"] [data-tr-marker="decision"]').length === 1,
      "Row gutter deduplicates Decision badge even when both manual and minutes reference [00:00]",
    );
    check(
      container.querySelector('[data-chunk-index="1"] [data-tr-marker="action"]') !== null,
      "Chunk 1 receives synced Action badge from Minutes",
    );

    // Filter by Actions verifies synced minutes marker is filterable
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-tr-filter="actions"]')!.click();
    });
    equal(
      [...container.querySelectorAll<HTMLElement>("[data-chunk-index]")].map((el) => el.getAttribute("data-chunk-index")),
      ["1"],
      "Actions filter isolates chunk 1 synced from Minutes",
    );
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-tr-filter="all"]')!.click();
    });

    // Minutes v2 update replaces previous minutes markers (moving Action to [00:00])
    await act(async () => {
      syncRes = syncMinutesMarkers(
        "mc_7a91b2c3d4e5f60718293a4b",
        "Session: mc_7a91b2c3d4e5f60718293a4b\n## Key Decisions\n- Launch Dec 12 [00:00]\n## Action Items\n| Alice | Kick off launch | Today | [00:00] |",
      );
    });
    equal(syncRes, 1, "syncMinutesMarkers updates cleanly on Minutes v2 revision");
    await renderView();
    check(
      container.querySelector('[data-chunk-index="0"] [data-tr-marker="action"]') !== null &&
        container.querySelector('[data-chunk-index="1"] [data-tr-marker="action"]') === null,
      "Minutes v2 revision replaces stale Action badge on chunk 1 with chunk 0",
    );

    // Per-row toggle buttons work on Transcript Canvas rows even after draft/submission
    const row1ToggleAction = container.querySelector<HTMLButtonElement>('[data-tr-toggle-action="1"]');
    check(row1ToggleAction !== null && row1ToggleAction.getAttribute("aria-pressed") === "false", "Row 1 + Action starts unpressed");
    await act(async () => {
      row1ToggleAction!.click();
    });
    await renderView();
    check(
      container.querySelector<HTMLButtonElement>('[data-tr-toggle-action="1"]')?.getAttribute("aria-pressed") === "true" &&
        container.querySelector('[data-chunk-index="1"] [data-tr-marker="action"]') !== null &&
        container.querySelector('[data-tr-filter="actions"]')?.textContent === "Actions (2)",
      "Per-row + Action toggle marks chunk 1 and updates Actions (2)",
    );
    // Calling toggleMeetingRowMarker again toggles it off cleanly
    let toggled = true;
    await act(async () => {
      toggled = toggleMeetingRowMarker("mc_7a91b2c3d4e5f60718293a4b", "action", 10_000);
    });
    equal(toggled, false, "Toggling again removes chunk 1 action marker");
    await renderView();
    check(
      container.querySelector('[data-tr-filter="actions"]')?.textContent === "Actions (1)",
      "Actions count returns to (1) after toggle off",
    );

    // Live transcript auto-scroll & Jump-to-live behavior while recording
    const scrollEntry = entryOf(
      {
        ...validFixture,
        payload: { ...validFixture.payload, session_id: "mc_7a91b2c3d4e5f60718293a4c", title: "Live Scroll Sync" },
      },
      99,
    );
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
              React.createElement(MeetingCaptureCard, { entry: scrollEntry }),
              React.createElement(CanvasDrawer),
            ),
          ),
        ),
      );
    });
    const scrollCard = container.querySelector<HTMLElement>('.mc-card[data-session-id="mc_7a91b2c3d4e5f60718293a4c"]')!;
    const beforeScrollCount = transcribeSuccessCount;
    await act(async () => {
      setMeetingLanguage("mc_7a91b2c3d4e5f60718293a4c", "yue");
      scrollCard.querySelector<HTMLButtonElement>("[data-mc-start]")!.click();
      await waitUntil(() => canvasSnapshot().active === "transcript:mc_7a91b2c3d4e5f60718293a4c", "Opens scroll test transcript tab");
    });
    const scrollContainer = container.querySelector<HTMLElement>('[data-session-id="mc_7a91b2c3d4e5f60718293a4c"] .cv-tr-scroll')!;
    let simScrollHeight = 800;
    Object.defineProperty(scrollContainer, "scrollHeight", { get: () => simScrollHeight, configurable: true });
    Object.defineProperty(scrollContainer, "clientHeight", { get: () => 300, configurable: true });
    scrollContainer.scrollTo = ((opts?: ScrollToOptions | number) => {
      if (typeof opts === "object" && opts !== null && typeof opts.top === "number") {
        scrollContainer.scrollTop = opts.top;
      }
    }) as typeof scrollContainer.scrollTo;

    await act(async () => {
      micCallbacks!.onSegment({
        index: 0,
        frames: 16000,
        durationMs: 10000,
        wavBytes: new Uint8Array([4, 5, 6]),
        base64: "BAUG",
      });
      await waitUntil(() => transcribeSuccessCount >= beforeScrollCount + 1, "Scroll test chunk 0 settles");
    });
    check(scrollContainer.scrollTop >= 800, "Live chunk auto-scrolls transcript container to latest");
    const yueTranscribe = transcribePayloads.at(-1);
    equal(yueTranscribe?.language, "yue", "yue session sends language hint");
    equal(yueTranscribe?.output_script, "zh-Hant-HK", "yue session sends output_script zh-Hant-HK");

    // Scrolling up > 48px pauses auto-follow and surfaces Jump to live pill with unseen count
    scrollContainer.scrollTop = 40;
    await act(async () => {
      scrollContainer.dispatchEvent(new Event("scroll"));
    });
    simScrollHeight = 920;
    await act(async () => {
      micCallbacks!.onSegment({
        index: 2,
        frames: 16000,
        durationMs: 10000,
        wavBytes: new Uint8Array([7, 8, 9]),
        base64: "BwgJ",
      });
      await waitUntil(() => transcribeSuccessCount >= beforeScrollCount + 2, "Scroll test chunk 2 settles");
    });
    equal(scrollContainer.scrollTop, 40, "Paused auto-follow keeps user scroll position when new chunk arrives");
    const jumpLiveBtn = container.querySelector<HTMLButtonElement>("[data-tr-jump-live]");
    check(
      jumpLiveBtn !== null && (jumpLiveBtn.textContent ?? "").includes("1") && (jumpLiveBtn.textContent ?? "").includes("Jump to live"),
      "Jump to live pill appears with unseen chunk count when scrolled up",
    );
    await act(async () => {
      jumpLiveBtn!.click();
    });
    check(scrollContainer.scrollTop >= 920, "Clicking Jump to live scrolls back to latest chunk");
    check(container.querySelector("[data-tr-jump-live]") === null, "Jump to live pill hides after returning to bottom");

    // Verify full-width .cv-minutes-doc and opaque full-bleed .cv-min-nav in canvas.css
    const canvasCss = require("node:fs").readFileSync(`${process.cwd()}/src/features/canvas/canvas.css`, "utf8") as string;
    const minDocBlock = /\.cv-minutes-doc\s*\{([^}]*)\}/.exec(canvasCss)?.[1] ?? "";
    check(!minDocBlock.includes("68ch") && !minDocBlock.includes("margin: 0 auto"), ".cv-minutes-doc fills full Canvas pane width");
    const minNavBlock = /\.cv-min-nav\s*\{([^}]*)\}/.exec(canvasCss)?.[1] ?? "";
    check(minNavBlock.includes("margin: 0 -12px 14px") && minNavBlock.includes("background: var(--color-ink-900)"), ".cv-min-nav is opaque and full-bleed inside .cv-body");

    // Non-Cantonese (en) session omits output_script on /api/chat-audio/transcribe.
    const enEntry = entryOf(
      {
        ...validFixture,
        payload: { ...validFixture.payload, session_id: "mc_7a91b2c3d4e5f60718293a4d", title: "EN Sync", language: "en" },
      },
      100,
    );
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
              React.createElement(MeetingCaptureCard, { entry: enEntry }),
              React.createElement(CanvasDrawer),
            ),
          ),
        ),
      );
    });
    const enCard = container.querySelector<HTMLElement>('.mc-card[data-session-id="mc_7a91b2c3d4e5f60718293a4d"]')!;
    const beforeEnCount = transcribeSuccessCount;
    await act(async () => {
      enCard.querySelector<HTMLButtonElement>("[data-mc-start]")!.click();
      await waitUntil(() => canvasSnapshot().active === "transcript:mc_7a91b2c3d4e5f60718293a4d", "Opens EN test transcript tab");
    });
    await act(async () => {
      micCallbacks!.onSegment({
        index: 0,
        frames: 16000,
        durationMs: 10000,
        wavBytes: new Uint8Array([1, 2, 3]),
        base64: "AQID",
      });
      await waitUntil(() => transcribeSuccessCount >= beforeEnCount + 1, "EN test chunk 0 settles");
    });
    const enTranscribe = transcribePayloads.at(-1);
    equal(enTranscribe?.language, "en", "en session sends language hint");
    equal(enTranscribe?.output_script, undefined, "en session omits output_script");

    console.log("meetingCapture checks passed");
  } finally {
    globalThis.fetch = previousFetch;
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
