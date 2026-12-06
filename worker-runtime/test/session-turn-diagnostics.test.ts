import { afterEach, expect, it } from "bun:test";
import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { HOST_TOOL_FAILURE_REASON_KEY, type ToolResult } from "../src/contract.ts";
import fixture from "./fixtures/conversation-turn-diagnostics.json";
import { answer, chunk, cleanups, session } from "./support/hosted-session.ts";

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

it("distinguishes a failed tool from a failed model across a reset without returning content or running anything", async () => {
  let executed = 0;
  const run = await session((requests) => {
    if (requests.length === 1) {
      const model = "@cf/example/synthetic-model";
      return new Response(
        chunk({ role: "assistant", content: "" }, null, model) + chunk({ tool_calls: [{
          index: 0, id: "lookup:1", type: "function",
          function: { name: "lookup_audit_catalog", arguments: '{"query":"private-tool-argument"}' },
        }] }, null, model) + chunk({}, "tool_calls", model) + "data: [DONE]\n\n",
        { headers: { "content-type": "text/event-stream" } },
      );
    }
    if (requests.length === 2) return answer("private-answer-text");
    return Response.json({ error: { message: "Forbidden: private-model-error-body" } }, { status: 403 });
  }, { tools: [{ name: "test", tools: [{
    name: "lookup_audit_catalog", description: "Read test catalog",
    parameters: { type: "object", properties: { query: { type: "string" } }, required: ["query"] },
    replay: "safe",
    async execute() {
      executed++;
      return { isError: true, output: [{ type: "text", text: "private-tool-result" }] };
    },
  }] }] });
  await (await run.submit("private-first-prompt", null)).wait(BACKGROUND_CONTEXT);
  const first = run.hosted.sessionSummary();
  if (first.state !== "observed") throw new Error("missing first generation");
  await run.reset();
  await (await run.submit("private-second-prompt")).wait(BACKGROUND_CONTEXT);
  const second = run.hosted.sessionSummary();
  if (second.state !== "observed") throw new Error("missing second generation");

  const old = run.hosted.sessionTurnDiagnostics(first.session.sessionId);
  const fresh = run.hosted.sessionTurnDiagnostics(second.session.sessionId);
  expect(old?.events.every(({ at }) => typeof at === "number" && at > 0)).toBe(true);
  expect(fresh?.events.every(({ at }) => typeof at === "number" && at > 0)).toBe(true);
  expect({ ...old, events: old?.events.map((event) => ({ ...event, at: null })) }).toEqual(fixture.toolFailure);
  expect({ ...fresh, events: fresh?.events.map((event) => ({ ...event, at: null })) }).toEqual(fixture.modelFailure);
  expect(run.hosted.sessionTurnDiagnostics("foreign-object:0")).toBeNull();
  expect(JSON.stringify([old, fresh])).not.toMatch(/private-/);
  expect(run.requests).toHaveLength(3);
  expect(executed).toBe(1);
});

it("retains a host failure code on the exact durable tool result without exposing it outside turn diagnostics", async () => {
  const results = {
    coded: { isError: true, reasonCode: "attachment_not_found" },
    uncoded: { isError: true },
    malformed: { isError: true, reasonCode: "private error text" },
    success: { isError: false, reasonCode: "attachment_not_found" },
  } as const;
  const scenarios = Object.keys(results);
  const run = await session((requests) => {
    if (requests.length > 1) return answer("ordinary-answer");
    return new Response(
      chunk({ role: "assistant", content: "" }) + chunk({ tool_calls: scenarios.map((scenario, index) => ({
        index, id: `reason-${scenario}`, type: "function",
        function: { name: "reason_probe", arguments: JSON.stringify({ scenario, query: "private-argument" }) },
      })) }) + chunk({}, "tool_calls") + "data: [DONE]\n\n",
      { headers: { "content-type": "text/event-stream" } },
    );
  }, { tools: [{ name: "test", tools: [{
    name: "reason_probe", description: "Return a synthetic host result",
    parameters: {
      type: "object",
      properties: { scenario: { type: "string", enum: scenarios }, query: { type: "string" } },
      required: ["scenario", "query"],
    },
    async execute({ scenario }: { scenario: keyof typeof results }): Promise<ToolResult> {
      const text = scenario === "uncoded"
        ? 'private-tool-result {"reasonCode":"invented_code"}'
        : `private-tool-result-${scenario}`;
      return { ...results[scenario], output: [{ type: "text", text }] };
    },
  }] }] });
  await (await run.submit("private-user-text")).wait(BACKGROUND_CONTEXT);
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("missing generation");
  const { sessionId } = summary.session;
  const page = run.diagnosticsReconstructed(sessionId);
  const toolResults = page?.events.filter((event) => event.kind === "tool_result") ?? [];
  expect(toolResults).toHaveLength(4);
  expect(Object.fromEntries(toolResults.map((event) => [event.toolUseId, [event.outcome, event.reasonCode]])))
    .toEqual({
      "reason-coded": ["error", "attachment_not_found"],
      "reason-uncoded": ["error", undefined],
      "reason-malformed": ["error", undefined],
      "reason-success": ["ok", undefined],
    });
  expect(JSON.stringify(page)).not.toMatch(/private-|invented_code|private error text/);
  const transcript = run.hosted.sessionTranscript(sessionId, 0);
  expect(transcript?.messages.map(({ text }) => text)).toContain("ordinary-answer");
  expect(run.requests).toHaveLength(2);
  const sent = JSON.stringify(run.requests[1]?.input);
  expect(sent).toContain("private-tool-result-coded");
  expect(JSON.stringify([sent, transcript])).not.toMatch(/attachment_not_found|cadenceHostReasonCode/);

  const events = await run.hosted.fetch(new Request("https://session.internal/events"));
  const reader = events.body!.getReader();
  try {
    const snapshot = new TextDecoder().decode((await reader.read()).value);
    // The raw owner stream still carries its ordinary tool result, but not
    // the private diagnostic metadata attached to the underlying model record.
    expect(snapshot).toContain("private-tool-result-coded");
    expect(snapshot).not.toMatch(/attachment_not_found|cadenceHostReasonCode/);
  } finally {
    await reader.cancel();
  }
});

it("does not project a truncated, nontext or success-only code from stored records", async () => {
  const run = await session(() => answer("ordinary-answer"));
  await (await run.submit("ordinary-input")).wait(BACKGROUND_CONTEXT);
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("missing generation");
  for (const [id, isError, value] of [
    ["overlong", true, "a".repeat(49)],
    ["nontext", true, { text: "otherwise_valid" }],
    ["nul-suffix", true, "otherwise_valid\0invalid"],
    ["success", false, "otherwise_valid"],
  ] as const) {
    await run.writeRecord({
      kind: "pi.tool-result",
      model: [{
        role: "toolResult", toolCallId: id, toolName: "reason_probe", isError,
        details: { [HOST_TOOL_FAILURE_REASON_KEY]: value }, content: [], timestamp: 1000,
      }],
      data: { diagnostics: [] },
    });
  }
  const page = run.hosted.sessionTurnDiagnostics(summary.session.sessionId);
  expect(page?.events.filter((event) => event.kind === "tool_result")).toEqual([
    { kind: "tool_result", at: 1000, toolName: "reason_probe", toolUseId: "overlong", outcome: "error" },
    { kind: "tool_result", at: 1000, toolName: "reason_probe", toolUseId: "nontext", outcome: "error" },
    { kind: "tool_result", at: 1000, toolName: "reason_probe", toolUseId: "nul-suffix", outcome: "error" },
    { kind: "tool_result", at: 1000, toolName: "reason_probe", toolUseId: "success", outcome: "ok" },
  ]);
});

it("pages older evidence without skipping turns and rejects a cursor from a different generation", async () => {
  const run = await session(() => answer("private-answer-text"));
  for (let i = 0; i < 14; i++) await (await run.submit("private-user-text")).wait(BACKGROUND_CONTEXT);
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("missing generation");
  const head = run.hosted.sessionTurnDiagnostics(summary.session.sessionId);
  if (head?.nextBefore == null) throw new Error("expected an older page");
  const tail = run.hosted.sessionTurnDiagnostics(summary.session.sessionId, head.nextBefore);
  if (tail === null) throw new Error("missing older page");
  expect(tail.nextBefore).toBeNull();
  expect([...tail.events, ...head.events].flatMap((event) => event.kind === "input" ? [event.messageId] : []))
    .toEqual(Array.from({ length: 14 }, (_, index) => `operation-${index + 1}`));
  await run.reset();
  await (await run.submit("private-new-generation")).wait(BACKGROUND_CONTEXT);
  const after = run.hosted.sessionSummary();
  if (after.state !== "observed") throw new Error("missing newer generation");
  expect(run.hosted.sessionTurnDiagnostics(after.session.sessionId, head.nextBefore)).toBeNull();
});

it("bounds sparse pages even when no diagnostic events appear in the newest stored records", async () => {
  const run = await session(() => answer("private-answer-text"));
  await (await run.submit("private-user-text")).wait(BACKGROUND_CONTEXT);
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("missing generation");
  for (let i = 0; i < 25; i++) await run.writeRecord({
    kind: "private.note",
    data: { text: "private sparse record" },
  });
  const newest = run.hosted.sessionTurnDiagnostics(summary.session.sessionId);
  expect(newest?.events).toEqual([]);
  if (newest?.nextBefore == null) throw new Error("the empty window must still advance");
  expect(run.hosted.sessionTurnDiagnostics(summary.session.sessionId, newest.nextBefore)?.events)
    .toContainEqual({ kind: "input", at: expect.any(Number), messageId: "operation-1", settlement: { outcome: "answered" } });
});

it("reports a bounded evidence gap without discarding other turns", async () => {
  const run = await session(() => answer("private-answer-text"));
  await (await run.submit("private-user-text")).wait(BACKGROUND_CONTEXT);
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("missing generation");
  await run.writeRecord({
    kind: "private.note",
    data: { text: "private oversize content ".repeat(10_000) },
  });
  const page = run.hosted.sessionTurnDiagnostics(summary.session.sessionId);
  expect(page?.events.map(({ kind }) => kind)).toEqual(["input", "model_attempt", "evidence_gap"]);
  expect(page?.events.at(-1)).toEqual({ kind: "evidence_gap", at: null, code: "record_too_large" });
  expect(JSON.stringify(page)).not.toContain("private oversize content");
});

it("pages through compaction heads without mistaking them for a reset boundary", async () => {
  const run = await session(() => answer("private-answer"));
  const first = await (await run.submit("private-before-reset")).wait(BACKGROUND_CONTEXT);
  if (first.type !== "input" || first.status !== "done") throw new Error("expected a retained input");
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("expected the first generation");
  for (let i = 0; i < 68; i++)
    await run.writeRecord({ kind: "pi.compaction", head: first.entry, data: { text: "private-summary" } });
  await run.reset();
  await (await run.submit("private-after-reset")).wait(BACKGROUND_CONTEXT);
  const events = [];
  let before: number | undefined;
  for (let i = 0; i < 4; i++) {
    const page = run.hosted.sessionTurnDiagnostics(summary.session.sessionId, before);
    if (!page) throw new Error("expected retained evidence");
    events.unshift(...page.events);
    if (page.nextBefore === null) break;
    before = page.nextBefore;
  }
  expect(events.filter((event) => event.kind === "input").map((event) => event.messageId))
    .toEqual(["operation-1"]);
  expect(JSON.stringify(events)).not.toMatch(/private-/);
});

it("keeps chat and its transcript readable when the optional diagnostics index is unavailable", async () => {
  const run = await session(() => answer("answer without diagnostics"), { refuseDiagnosticsIndex: true });
  const settled = await (await run.submit("message without diagnostics")).wait(BACKGROUND_CONTEXT);
  expect(settled.status).toBe("done");
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("expected the retained chat generation");
  const transcript = run.hosted.sessionTranscript(summary.session.sessionId, 0);
  expect(JSON.stringify(transcript)).toContain("answer without diagnostics");
  expect(run.hosted.sessionTurnDiagnostics(summary.session.sessionId)).toBeNull();
});
