import { Database } from "bun:sqlite";
import { afterEach, describe, expect, it } from "bun:test";
import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import type { SqliteDatabase, SqliteExecutor, SqliteValue } from "@earendil-works/chord/sqlite";
import { Harness } from "@earendil-works/pi-durable";
import { SqliteStorage } from "@earendil-works/pi-durable/storage/sqlite";
import {
  BOARD_MESSAGE_KIND,
  type GenerationIdentity,
  type ThreadEntry,
} from "../src/contract.ts";
import {
  HISTORY_HITS_CHARS_MAX,
  HISTORY_SCAN_MAX,
  HISTORY_SNIPPET_MAX,
  HISTORY_WINDOW_CHARS_MAX,
  HISTORY_WINDOW_ENTRY_MAX,
  readThreadWindow,
  searchThreadHistory,
} from "../src/history-search.ts";
import { defaultModel } from "../src/model.ts";
import type { ModelTaskContext } from "../src/model-task-context.ts";
import { answer, chunk } from "./support/hosted-session.ts";

const cleanups: Array<() => Promise<void>> = [];

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

function toolCallResponse(id: string, name: string, args: unknown) {
  return new Response(
    chunk({ role: "assistant", content: "" }) +
      chunk({
        tool_calls: [
          {
            index: 0,
            id,
            type: "function",
            function: { name, arguments: JSON.stringify(args) },
          },
        ],
      }) +
      chunk({}, "tool_calls") +
      "data: [DONE]\n\n",
    { headers: { "content-type": "text/event-stream" } },
  );
}

function sqliteFacade(database: Database): SqliteDatabase {
  const executor: SqliteExecutor = {
    async exec(sql) { database.exec(sql); },
    async run(sql, ...params) { database.prepare(sql).run(...(params as never[])); },
    async runCounted(sql: string, ...params: SqliteValue[]) {
      return Number(database.prepare(sql).run(...(params as never[])).changes);
    },
    async get<T extends object>(sql: string, ...params: SqliteValue[]) {
      return (database.prepare(sql).get(...(params as never[])) as T | null | undefined) ?? undefined;
    },
    async all<T extends object>(sql: string, ...params: SqliteValue[]) {
      return database.prepare(sql).all(...(params as never[])) as T[];
    },
  };
  return {
    ...executor,
    async transaction<T>(callback: (transaction: SqliteExecutor) => Promise<T>) {
      database.exec("BEGIN");
      try {
        const result = await callback(executor);
        database.exec("COMMIT");
        return result;
      } catch (error) {
        database.exec("ROLLBACK");
        throw error;
      }
    },
    async close() {},
  };
}

describe("CAD-2934 history search unit & boundary behavior", () => {
  const secretToolToken = ["ghp", "1234567890abcdef1234567890abcdef1234"].join("_");
  const secretUserToken = ["ghp", "ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"].join("_");
  const entries: ThreadEntry[] = [
    { seq: 1, role: "user", kind: "user", text: "Hello, let's plan the invoice cutoff.", created: "2026-11-28T01:00:00Z" },
    { seq: 2, role: "assistant", kind: "thinking", text: "Private internal chain of thought mentioning invoice cutoff and secret token." },
    { seq: 3, role: "assistant", kind: "tool_result", text: `Raw tool output mentioning invoice cutoff and ${secretToolToken}.` },
    { seq: 4, role: "assistant", kind: "assistant", text: "Understood: cutoff is Friday 17:00 UTC.", created: "2026-11-28T01:00:05Z" },
    { seq: 5, role: "user", kind: "user", text: `我們的每週報告格式改成先寫結論再列三點待辦。另外這是一把測試 token ${secretUserToken}。`, created: "2026-11-28T02:00:00Z" },
    { seq: 6, role: "assistant", kind: "assistant", text: "已記住週報格式範本：先寫結論再列待辦。", created: "2026-11-28T02:00:05Z" },
    { seq: 7, role: "assistant", kind: "assistant", text: "Invoice details and monthly cutoff are unrelated here." },
  ];

  it("ranks exact phrase hits first, supports CJK bigrams, ignores thinking/tool_result, and scrubs secrets", () => {
    const res = searchThreadHistory(entries, { query: "invoice cutoff" });
    expect(res.searched_entries).toBe(5);
    expect(res.hits.length).toBeGreaterThanOrEqual(1);
    expect(res.hits[0]!.seq).toBe(1);
    expect(res.hits[0]!.exact_phrase).toBe(true);
    expect(res.hits.some((h) => h.seq === 2 || h.seq === 3)).toBe(false);

    const cjk = searchThreadHistory(entries, { query: "週報格式" });
    expect(cjk.hits.length).toBeGreaterThanOrEqual(1);
    expect(cjk.hits.some((h) => h.seq === 6)).toBe(true);
    for (const hit of cjk.hits) {
      expect(hit.snippet).not.toContain(secretUserToken);
    }
    const scrubbed = searchThreadHistory(entries, { query: "測試" });
    expect(scrubbed.hits[0]!.snippet).toContain("[redacted:secret]");
  });

  it("reads bounded windows of visible entries and refuses thinking/tool_result sequences", () => {
    const win = readThreadWindow(entries, { around_seq: 4, before: 1, after: 1 });
    expect(win.entries.map((e) => e.seq)).toEqual([1, 4, 5]);
    expect(win.entries.find((e) => e.seq === 5)?.text).toContain("[redacted:secret]");
    expect(() => readThreadWindow(entries, { around_seq: 2 })).toThrow(/not_found/);
    expect(() => readThreadWindow(entries, { around_seq: 3 })).toThrow(/not_found/);
  });

  it("rejects unknown parameters, control characters, and enforces snippet/window caps", () => {
    expect(() => searchThreadHistory(entries, { query: "invoice", conversationId: "other" })).toThrow(/invalid_request/);
    expect(() => searchThreadHistory(entries, { query: "bad\u0007query" })).toThrow(/invalid_request/);
    expect(() => readThreadWindow(entries, { around_seq: 1, conversationId: "other" })).toThrow(/invalid_request/);

    const hugeEntries: ThreadEntry[] = Array.from({ length: HISTORY_SCAN_MAX + 5 }, (_, idx) => ({
      seq: idx + 1,
      role: "user",
      kind: "user",
      text: `turn-${idx + 1} needle-match ${"x".repeat(HISTORY_WINDOW_ENTRY_MAX + 200)}`,
    }));
    const capped = searchThreadHistory(hugeEntries, { query: "needle-match", limit: 10 });
    expect(capped.truncated).toBe(true);
    expect(capped.searched_entries).toBe(HISTORY_SCAN_MAX);
    const totalSnippetChars = capped.hits.reduce((sum, hit) => sum + hit.snippet.length, 0);
    expect(totalSnippetChars).toBeLessThanOrEqual(HISTORY_HITS_CHARS_MAX);
    for (const hit of capped.hits) {
      expect(hit.snippet.length).toBeLessThanOrEqual(HISTORY_SNIPPET_MAX + 2);
    }

    const bigWin = readThreadWindow(hugeEntries, { around_seq: HISTORY_SCAN_MAX + 2, before: 6, after: 3 });
    const winChars = bigWin.entries.reduce((sum, e) => sum + e.text.length, 0);
    expect(winChars).toBeLessThanOrEqual(HISTORY_WINDOW_CHARS_MAX);
    expect(bigWin.entries.every((e) => e.text.length <= HISTORY_WINDOW_ENTRY_MAX)).toBe(true);
  });
});

describe("CAD-2934 HostedSession historySearch integration", () => {
  async function openHosted(opts: {
    historySearch?: boolean;
    authorizeTool?: (name: string) => Promise<void>;
    respond: (requests: Array<{ input: Record<string, unknown> }>) => Response;
  }) {
    const { HostedSession } = await import("../src/hosted-session.ts");
    const database = new Database(":memory:");
    const sql = {
      exec(query: string, ...bindings: (string | number | null)[]) {
        if (/^\s*(SELECT|PRAGMA|WITH)/i.test(query)) {
          return { toArray: () => database.prepare(query).all(...bindings) };
        }
        database.prepare(query).run(...bindings);
        return { toArray: () => [] };
      },
    };
    const requests: Array<{ input: Record<string, unknown> }> = [];
    const hosted = new HostedSession(
      { id: { name: "conv", toString: () => "obj-history-test" }, storage: { sql, get: async () => undefined } } as never,
      {} as never,
      {
        modelAlias: "default",
        historySearch: opts.historySearch,
        async requestModel(input: Record<string, unknown>, _identity: GenerationIdentity) {
          requests.push({ input });
          return opts.respond(requests);
        },
        tools: [],
        authorizeTool: opts.authorizeTool ?? (async () => {}),
        toolRefusal: () => undefined,
      },
    );
    const wired = hosted as unknown as {
      models: never;
      registry: never;
      modelTaskContext: ModelTaskContext;
      harness: unknown;
    };
    const harness = await Harness.open(
      await SqliteStorage.open(sqliteFacade(database), { prefix: "pi_" }),
      {
        models: wired.models,
        registry: wired.registry,
        telemetry: wired.modelTaskContext.telemetry,
        settings: () => ({ retry: { enabled: false }, compaction: { backgroundTokens: 0, keepRecentTokens: 20_000 } }),
      },
      BACKGROUND_CONTEXT,
    );
    cleanups.push(async () => {
      await harness.close(BACKGROUND_CONTEXT);
      database.close();
    });
    const conversation = await harness.root(BACKGROUND_CONTEXT, {
      agent: { model: { provider: defaultModel("default").provider, modelId: "default" } },
    });
    wired.harness = {
      pi: async () => harness,
      session: () => ({ id: conversation.id, watch: () => conversation.watch(BACKGROUND_CONTEXT) }),
      conversation: async () => conversation,
      pending: async () => [],
    };
    let n = 0;
    return {
      requests,
      async ask(content: string) {
        const id = `op-${++n}`;
        const turn = await conversation.submit(
          { type: "input", requestId: id, content, entry: { kind: BOARD_MESSAGE_KIND, data: { messageId: id, transcriptRole: "operator" } } },
          BACKGROUND_CONTEXT,
        );
        return turn.wait(BACKGROUND_CONTEXT);
      },
    };
  }

  it("omits search_history and read_history when historySearch is not enabled", async () => {
    const sess = await openHosted({ respond: () => answer("No extra tools.") });
    await sess.ask("hello");
    const toolNames = ((sess.requests[0]!.input.tools ?? []) as Array<{ function?: { name?: string } }>).map(
      (t) => t.function?.name,
    );
    expect(toolNames).not.toContain("search_history");
    expect(toolNames).not.toContain("read_history");
  });

  it("executes search_history and read_history over the session transcript, rejects unknown args, and enforces live authorizeTool", async () => {
    const toolResults: string[] = [];
    let allow = true;
    const sess = await openHosted({
      historySearch: true,
      authorizeTool: async () => {
        if (!allow) throw new Error("session_revoked");
      },
      respond: (requests) => {
        const last = requests.at(-1)?.input as { messages?: Array<{ role?: string; content?: unknown }> };
        for (const msg of last?.messages ?? []) {
          if (msg.role === "tool" && typeof msg.content === "string") toolResults.push(msg.content);
        }
        if (requests.length === 1) return answer("Recorded code ALPHA-9942.");
        if (requests.length === 2) {
          return toolCallResponse("c-bad", "search_history", { query: "ALPHA-9942", conversationId: "other" });
        }
        if (requests.length === 3) {
          return toolCallResponse("c-search", "search_history", { query: "ALPHA-9942" });
        }
        if (requests.length === 4) {
          const hit = JSON.parse(toolResults.at(-1)!) as { hits: Array<{ seq: number }> };
          expect(hit.hits.length).toBeGreaterThanOrEqual(1);
          return toolCallResponse("c-read", "read_history", { around_seq: hit.hits[0]!.seq, before: 1, after: 1 });
        }
        if (requests.length === 5) return answer("Found ALPHA-9942.");
        if (requests.length === 6) {
          allow = false;
          return toolCallResponse("c-revoked", "search_history", { query: "ALPHA-9942" });
        }
        return answer("Refused cleanly.");
      },
    });

    await sess.ask("Remember release code ALPHA-9942.");
    await sess.ask("Look up the release code and read around it.");
    expect(toolResults.some((r) => r.includes("unknown field") && r.includes("conversationId"))).toBe(true);
    expect(toolResults.some((r) => r.includes('"hits"') && r.includes("ALPHA-9942"))).toBe(true);
    expect(toolResults.some((r) => r.includes('"entries"') && r.includes("ALPHA-9942"))).toBe(true);

    await sess.ask("Try search after revocation.");
    expect(toolResults.at(-1)).toContain("session_revoked");
  });
});
