import { allowPrivateReads, resetPrivateSession } from "../src/lib/privateSession";
import { openBoardSocketStream } from "../src/lib/boardSocket";
import { setSessionKey } from "../src/lib/sessionKey";
import type { EventSourceLike } from "../src/lib/sse";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

function equal(actual: unknown, expected: unknown, msg: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${msg}: expected ${e}, got ${a}`);
}

const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

class FakeWebSocket {
  static instances: FakeWebSocket[] = [];
  readyState = 0; // WS_CONNECTING
  readonly sent: Array<Record<string, unknown> | string> = [];
  readonly listeners = new Map<string, Set<(event: Record<string, unknown>) => void>>();
  closedByClient: { code?: number; reason?: string } | null = null;

  constructor(readonly url: string) {
    FakeWebSocket.instances.push(this);
  }

  addEventListener(type: string, listener: (event: Record<string, unknown>) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  send(raw: string): void {
    if (this.readyState !== 1) throw new Error("Socket not open");
    if (raw === "ping") {
      this.sent.push(raw);
      return;
    }
    this.sent.push(JSON.parse(raw) as Record<string, unknown>);
  }

  close(code?: number, reason?: string): void {
    if (this.readyState === 3) return;
    this.readyState = 3;
    this.closedByClient = { code, reason };
  }

  openFromServer(): void {
    this.readyState = 1;
    for (const listener of this.listeners.get("open") ?? []) listener({});
    this.serverSend({ v: 1, type: "welcome", build: "test-build" });
  }

  serverSend(frame: Record<string, unknown>): void {
    const event = { data: JSON.stringify(frame) };
    for (const listener of [...(this.listeners.get("message") ?? [])]) {
      listener(event);
    }
  }
}

class FakeFallbackSource implements EventSourceLike {
  readyState = 0;
  onerror: ((e: Event) => void) | null = null;
  onopen: ((e: Event) => void) | null = null;
  closed = false;
  private readonly listeners = new Map<string, Array<(e: MessageEvent<string>) => void>>();

  constructor(readonly url: string) {}

  addEventListener(type: string, listener: (e: MessageEvent<string>) => void): void {
    const arr = this.listeners.get(type) ?? [];
    arr.push(listener);
    this.listeners.set(type, arr);
  }

  close(): void {
    this.closed = true;
    this.readyState = 2;
  }

  emitOpen(): void {
    this.readyState = 1;
    this.onopen?.(new Event("open"));
  }

  emit(type: string, data: string): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener({ data, lastEventId: "" } as MessageEvent<string>);
    }
  }
}

async function main(): Promise<void> {
  const oldWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  const oldStorage = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  const storage = new Map<string, string>();
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: {
      getItem: (k: string) => storage.get(k) ?? null,
      setItem: (k: string, v: string) => {
        storage.set(k, v);
      },
      removeItem: (k: string) => {
        storage.delete(k);
      },
    },
  });
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: {
      WebSocket: FakeWebSocket,
      location: { protocol: "https:", host: "board.example.test" },
      dispatchEvent: () => true,
    },
  });

  try {
    setSessionKey(null);
    allowPrivateReads();

    // 1. Query params other than `?after=` bypass WS and delegate to HTTP SSE.
    {
      const fallbacks: FakeFallbackSource[] = [];
      const src = openBoardSocketStream("/api/human-threads/stream?foo=1", (url) => {
        const fb = new FakeFallbackSource(url);
        fallbacks.push(fb);
        return fb;
      });
      equal(fallbacks.length, 1, "unexpected query delegates to HTTP SSE");
      equal(FakeWebSocket.instances.length, 0, "unexpected query does not open /api/ws");
      src.close();
    }

    // 2. Channels /api/human-threads/stream multiplexes over /api/ws with sibling board stream,
    // receives invalidations and previews, and unsubscribes cleanly without disturbing board.
    {
      const fallbacks: FakeFallbackSource[] = [];
      const boardEvents: string[] = [];
      const channelEvents: Array<{ type: string; data: string }> = [];
      let channelOpened = 0;

      const boardSub = openBoardSocketStream("/api/stream?entities=1&accept_degraded=1", (url) => {
        const fb = new FakeFallbackSource(url);
        fallbacks.push(fb);
        return fb;
      });
      boardSub.addEventListener("issues", (e) => boardEvents.push(e.data));

      const chanSub = openBoardSocketStream("/api/human-threads/stream?after=4", (url) => {
        const fb = new FakeFallbackSource(url);
        fallbacks.push(fb);
        return fb;
      });
      chanSub.onopen = () => {
        channelOpened += 1;
      };
      chanSub.addEventListener("human_threads", (e) =>
        channelEvents.push({ type: "human_threads", data: e.data }),
      );
      chanSub.addEventListener("human_threads_preview", (e) =>
        channelEvents.push({ type: "human_threads_preview", data: e.data }),
      );

      equal(FakeWebSocket.instances.length, 1, "both streams share one WebSocket");
      const ws = FakeWebSocket.instances[0]!;
      equal(ws.url, "wss://board.example.test/api/ws", "connects to hosted /api/ws");

      ws.openFromServer();
      await flush();

      const sentCmds = ws.sent.filter((f): f is Record<string, unknown> => typeof f !== "string");
      const boardCmd = sentCmds.find((f) => f.type === "subscribe_board");
      const chanCmd = sentCmds.find((f) => f.type === "subscribe_human_threads");
      assert(boardCmd, "sent subscribe_board command");
      assert(chanCmd, "sent subscribe_human_threads command");

      const boardSubId = String(boardCmd.subId);
      const chanSubId = String(chanCmd.subId);

      ws.serverSend({ v: 1, id: boardSubId, type: "stream_open", subId: boardSubId });
      ws.serverSend({ v: 1, id: chanSubId, type: "stream_open", subId: chanSubId });
      equal(channelOpened, 1, "stream_open fires Channels onopen");

      ws.serverSend({
        v: 1,
        type: "stream_event",
        subId: chanSubId,
        event: "human_threads",
        data: JSON.stringify({ scopes: ["rooms", "room"], room: "grp_1" }),
      });
      ws.serverSend({
        v: 1,
        type: "stream_event",
        subId: chanSubId,
        event: "human_threads_preview",
        data: JSON.stringify({
          room: "grp_1",
          agent_id: "ag_1",
          alias: "alex",
          state: "streaming",
          text: "Drafting reply",
        }),
      });
      equal(channelEvents.length, 2, "receives both human_threads and preview frames over WS");

      // Closing Channels sends unsubscribe while board subscription stays live.
      chanSub.close();
      const unsubCmd = ws.sent.find(
        (f): f is Record<string, unknown> =>
          typeof f !== "string" && f.type === "unsubscribe" && f.subId === chanSubId,
      );
      assert(unsubCmd, "sends unsubscribe frame for Channels sub");
      assert(ws.readyState === 1, "shared socket stays open for board sub");

      ws.serverSend({
        v: 1,
        type: "stream_event",
        subId: boardSubId,
        event: "issues",
        data: '{"resources":["issues"]}',
      });
      equal(boardEvents, ['{"resources":["issues"]}'], "board stream keeps receiving events");
      equal(fallbacks.length, 0, "no HTTP fallback used when WS handles subscribe_human_threads");

      // Keep boardSub open for the next check on unknown_command fallback on the active socket.
      // 3. Unknown command error on older backend falls back Channels cleanly to HTTP SSE
      // without tearing down the sibling board subscription.
      const chanFallbackSub = openBoardSocketStream("/api/human-threads/stream", (url) => {
        const fb = new FakeFallbackSource(url);
        fallbacks.push(fb);
        return fb;
      });
      let fallbackErrors = 0;
      let fallbackOpens = 0;
      const fallbackEvents: string[] = [];
      chanFallbackSub.onerror = () => {
        fallbackErrors += 1;
      };
      chanFallbackSub.onopen = () => {
        fallbackOpens += 1;
      };
      chanFallbackSub.addEventListener("human_threads", (e) => fallbackEvents.push(e.data));

      await flush();
      const subCmd2 = ws.sent
        .filter(
          (f): f is Record<string, unknown> =>
            typeof f !== "string" && f.type === "subscribe_human_threads",
        )
        .at(-1)!;
      assert(subCmd2 && subCmd2.subId !== chanSubId, "dispatches second subscribe_human_threads");

      ws.serverSend({
        v: 1,
        id: String(subCmd2.id),
        type: "error",
        code: "unknown_command",
        message: "Unsupported command",
      });

      equal(fallbackErrors, 0, "unknown_command does not trigger failClosed onerror");
      equal(fallbacks.length, 1, "delegates Channels stream to HTTP SSE fallback");
      fallbacks[0]!.emitOpen();
      fallbacks[0]!.emit("human_threads", '{"scopes":["rooms"]}');
      equal(fallbackOpens, 1, "HTTP fallback onopen forwards to caller");
      equal(fallbackEvents, ['{"scopes":["rooms"]}'], "HTTP fallback events forward to caller");

      // Sibling board stream continues working uninterrupted on the same WebSocket.
      ws.serverSend({
        v: 1,
        type: "stream_event",
        subId: boardSubId,
        event: "issues",
        data: '{"resources":["overview"]}',
      });
      equal(
        boardEvents,
        ['{"resources":["issues"]}', '{"resources":["overview"]}'],
        "sibling board stream unaffected by Channels unknown_command fallback",
      );

      // Immediate reconnect during cooldown skips WS subscribe_human_threads and uses HTTP directly.
      const sentCountBeforeCooldown = ws.sent.length;
      const cooldownSub = openBoardSocketStream("/api/human-threads/stream", (url) => {
        const fb = new FakeFallbackSource(url);
        fallbacks.push(fb);
        return fb;
      });
      await flush();
      equal(fallbacks.length, 2, "cooldown routes immediately to HTTP SSE fallback");
      equal(ws.sent.length, sentCountBeforeCooldown, "does not retry unknown_command during cooldown");

      cooldownSub.close();
      chanFallbackSub.close();
      boardSub.close();
    }

    // 4. A stalled upgrade closes the socket and delivers updates over HTTP.
    {
      resetPrivateSession();
      allowPrivateReads();
      const realSetTimeout = globalThis.setTimeout;
      const realClearTimeout = globalThis.clearTimeout;
      const due = new Map<number, () => void>();
      let nextTimer = 1_000_000;
      globalThis.setTimeout = (handler, delay, ...args) => {
        if (typeof handler !== "function" || delay === undefined || delay > 15_000) {
          return realSetTimeout(handler, delay, ...args);
        }
        const id = nextTimer++;
        due.set(id, () => handler(...args));
        return id;
      };
      globalThis.clearTimeout = (id) => {
        if (id === undefined || !due.delete(id)) realClearTimeout(id);
      };
      try {
        const fallbacks: FakeFallbackSource[] = [];
        const updates: string[] = [];
        const stream = openBoardSocketStream("/api/stream", (url) => {
          const fallback = new FakeFallbackSource(url);
          fallbacks.push(fallback);
          return fallback;
        });
        stream.addEventListener("issues", (event) => updates.push(event.data));
        const ws = FakeWebSocket.instances.at(-1)!;
        equal(ws.readyState, 0, "stalled upgrade is connecting");
        equal(fallbacks.length, 0, "HTTP does not race the initial upgrade");
        for (const expire of [...due.values()]) expire();
        equal(ws.readyState, 3, "stalled upgrade is closed");
        equal(fallbacks.map((fallback) => fallback.url), ["/api/stream"], "HTTP receives the subscription");
        fallbacks[0]!.emitOpen();
        fallbacks[0]!.emit("issues", '{"resources":["issues"]}');
        equal(stream.readyState, 1, "HTTP fallback opens the existing stream");
        equal(updates, ['{"resources":["issues"]}'], "live updates reach the existing listener");
        stream.close();
      } finally {
        globalThis.setTimeout = realSetTimeout;
        globalThis.clearTimeout = realClearTimeout;
      }
    }

    console.log("boardSocket checks passed");
  } finally {
    resetPrivateSession();
    if (oldWindow) Object.defineProperty(globalThis, "window", oldWindow);
    else Reflect.deleteProperty(globalThis, "window");
    if (oldStorage) Object.defineProperty(globalThis, "sessionStorage", oldStorage);
    else Reflect.deleteProperty(globalThis, "sessionStorage");
  }
}

main().catch((err) => {
  setTimeout(() => {
    throw err;
  });
});
