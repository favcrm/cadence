import { afterEach, describe, expect, it } from "bun:test";
import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { answer, chunk, cleanups, session } from "./support/hosted-session.ts";

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

const toolRound = (
  ...calls: readonly { id: string; name: string; args: unknown }[]
) =>
  new Response(
    chunk({ role: "assistant", content: "" }) +
      chunk({
        tool_calls: calls.map(({ id, name, args }, index) => ({
          index,
          id,
          type: "function",
          function: { name, arguments: JSON.stringify(args) },
        })),
      }) +
      chunk({}, "tool_calls") +
      "data: [DONE]\n\n",
    { headers: { "content-type": "text/event-stream" } },
  );

const toolCallResponse = (id: string, name: string, args: unknown) => toolRound({ id, name, args });

const renderParameters = {
  type: "object",
  properties: { name: { type: "string" }, title: { type: "string" } },
  required: ["name", "title"],
  additionalProperties: false,
};

describe("prepareArguments schema validation errors", () => {
  it("reports missing fields, wrong types, fractional integers, and unknown fields without echoing values", async () => {
    const calls: unknown[] = [];
    const seenToolResults: string[] = [];
    const run = await session(
      (requests) => {
        const last = requests.at(-1)?.input as {
          messages?: Array<{ role?: string; content?: unknown }>;
        };
        for (const msg of last?.messages ?? []) {
          if (msg.role === "tool" && typeof msg.content === "string") {
            seenToolResults.push(msg.content);
          }
        }
        switch (requests.length) {
          case 1:
            return toolCallResponse("call-missing", "demo_call", {
              app: "waba",
              operation: "whatsapp.reply.stage",
            });
          case 2:
            return toolCallResponse("call-wrong-type", "demo_call", {
              app: "waba",
              operation: "whatsapp.reply.stage",
              args: '{"secret":"SENTINEL_VALUE"}',
            });
          case 3:
            return toolCallResponse("call-fractional", "demo_call", {
              app: "waba",
              operation: "whatsapp.reply.stage",
              args: {},
              revision: 1.5,
            });
          case 4:
            return toolCallResponse("call-extra", "demo_call", {
              app: "waba",
              operation: "whatsapp.reply.stage",
              args: {},
              unexpected: "SENTINEL_EXTRA",
            });
          case 5:
            return toolCallResponse("call-valid", "demo_call", {
              app: "waba",
              operation: "whatsapp.reply.stage",
              args: { provider: "linked" },
              revision: 2,
            });
          default:
            return answer("Recovered.");
        }
      },
      {
        tools: [
          {
            name: "test",
            tools: [
              {
                name: "demo_call",
                description: "Synthetic tool for schema validation tests.",
                parameters: {
                  type: "object",
                  properties: {
                    app: { type: "string", minLength: 1 },
                    operation: { type: "string", minLength: 1 },
                    args: { type: "object", additionalProperties: true },
                    revision: { type: "integer" },
                  },
                  required: ["app", "operation", "args"],
                  additionalProperties: false,
                },
                replay: "safe",
                async execute(input: unknown) {
                  calls.push(input);
                  return { output: [{ type: "text", text: "ok" }] };
                },
              },
            ],
          },
        ],
      },
    );

    await (await run.submit("test schema errors")).wait(BACKGROUND_CONTEXT);

    expect(calls).toEqual([
      {
        app: "waba",
        operation: "whatsapp.reply.stage",
        args: { provider: "linked" },
        revision: 2,
      },
    ]);

    const finalResults = seenToolResults.slice(-5);
    expect(finalResults).toHaveLength(5);
    expect(finalResults[0]).toContain('Tool "demo_call" arguments do not match the declared schema:');
    expect(finalResults[0]).toContain("args: missing");

    expect(finalResults[1]).toContain("args: expected object, got string");
    expect(finalResults[1]).not.toContain("SENTINEL_VALUE");

    expect(finalResults[2]).toContain("revision: expected integer, got number");

    expect(finalResults[3]).toContain("unexpected: unknown field");
    expect(finalResults[3]).not.toContain("SENTINEL_EXTRA");

    expect(finalResults[4]).toBe("ok");
  });
});

it("retains schema rejection reasons and stops a second invalid round even alongside a different tool", async () => {
  let turn = "failed";
  let before = 0;
  const saved: unknown[] = [];
  const run = await session(
    (requests) => {
      switch (requests.length - before) {
        case 1:
          return toolCallResponse(`${turn}-missing-name`, "render", { title: "Synthetic" });
        case 2:
          return toolCallResponse(`${turn}-lookup`, "source", { present: false });
        case 3:
          return toolRound(
            {
              id: `${turn}-correction`,
              name: "render",
              args: { name: "synthetic.html", ...(turn === "corrected" && { title: "Synthetic" }) },
            },
            { id: `${turn}-side-read`, name: "source", args: { present: true } },
          );
        default:
          return answer("Report the draft.");
      }
    },
    {
      tools: [
        {
          name: "fixture",
          tools: [
            {
              name: "render",
              description: "Save a synthetic draft.",
              retryInvalidInputOnce: true,
              parameters: renderParameters,
              async execute(input: unknown) {
                saved.push(input);
                return { output: [{ type: "text", text: "Saved." }] };
              },
            },
            {
              name: "source",
              description: "Read a synthetic source.",
              parameters: {
                type: "object",
                properties: { present: { type: "boolean" } },
                required: ["present"],
              },
              async execute({ present }: { present: boolean }) {
                return present
                  ? { output: [{ type: "text", text: "Source ready." }] }
                  : { isError: true, reasonCode: "attachment_not_found" };
              },
            },
          ],
        },
      ],
    },
  );

  const result = await (await run.submit("Try the first draft.")).wait(BACKGROUND_CONTEXT);
  expect(result).toMatchObject({ status: "unanswered", reason: "turn_limit" });
  expect(run.requests).toHaveLength(3);
  expect(saved).toEqual([]);
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("missing diagnostic generation");
  const page = run.diagnosticsReconstructed(summary.session.sessionId);
  const results = page?.events.filter((event) => event.kind === "tool_result") ?? [];
  expect(Object.fromEntries(results.map((event) => [event.toolUseId, [event.outcome, event.reasonCode]])))
    .toEqual({
      "failed-missing-name": ["error", "invalid_input"],
      "failed-lookup": ["error", "attachment_not_found"],
      "failed-correction": ["error", "invalid_input"],
      "failed-side-read": ["ok", undefined],
    });
  expect(JSON.stringify(page)).not.toMatch(/Synthetic|synthetic\.html|declared schema/);
  expect(JSON.stringify(run.requests[2]?.input)).not.toMatch(/cadenceHostReasonCode|attachment_not_found/);

  // A new user input gets its own correction, even after the first turn ends on a refusal.
  turn = "corrected";
  before = run.requests.length;
  await (await run.submit("Try a new draft, with a correction.")).wait(BACKGROUND_CONTEXT);
  expect(run.requests).toHaveLength(before + 4);
  expect(saved).toEqual([{ name: "synthetic.html", title: "Synthetic" }]);
});

it.each(["mixed", "handler"] as const)("bounds schema-rejected rounds without counting handler errors (%s)", async (scenario) => {
  const saved: string[] = [];
  const run = await session(
    (requests) => {
      const round = requests.length;
      if (round > 2) return answer("Stopped without retrying the handler.");
      const name = `draft-${round}.html`;
      if (scenario === "handler")
        return toolCallResponse(`handler-${round}`, "render", { name, title: "Unapproved" });
      return toolRound(
        {
          id: `invalid-${round}`,
          name: "render",
          args: round === 1 ? { title: "Missing name" } : { name: "missing-title.html" },
        },
        { id: `saved-${round}`, name: "render", args: { name, title: "Approved" } },
      );
    },
    { tools: [{ name: "test", tools: [{
      name: "render",
      description: "Save a synthetic document.",
      retryInvalidInputOnce: true,
      parameters: renderParameters,
      async execute({ name, title }: { name: string; title: string }) {
        if (title === "Unapproved")
          return { isError: true, reasonCode: "invalid_input", output: [{ type: "text", text: "Unapproved template." }] };
        saved.push(name);
        return { output: [{ type: "text", text: "Saved." }] };
      },
    }] }] },
  );

  const result = await (await run.submit("Prepare the synthetic draft.")).wait(BACKGROUND_CONTEXT);
  if (scenario === "mixed") {
    expect(result).toMatchObject({ status: "unanswered", reason: "turn_limit" });
    expect(run.requests).toHaveLength(2);
    expect(saved).toEqual(["draft-1.html", "draft-2.html"]);
  } else {
    expect(result).toMatchObject({ status: "done" });
    expect(run.requests).toHaveLength(3);
    expect(saved).toEqual([]);
  }
  const summary = run.hosted.sessionSummary();
  if (summary.state !== "observed") throw new Error("missing diagnostic generation");
  const codes = run.diagnosticsReconstructed(summary.session.sessionId)?.events.flatMap((event) =>
    event.kind === "tool_result" && event.outcome === "error" ? [event.reasonCode] : []);
  expect(codes).toEqual(["invalid_input", "invalid_input"]);
});
