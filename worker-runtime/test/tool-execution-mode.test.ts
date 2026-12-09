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

const yieldMacrotask = () =>
  new Promise<void>((resolve) => {
    setImmediate(resolve);
  });

const tagParameters = {
  type: "object",
  properties: { tag: { type: "string" } },
  required: ["tag"],
  additionalProperties: false,
} as const;

describe("selective tool executionMode", () => {
  it("defaults omitted executionMode to sequential (fail-closed)", async () => {
    const events: string[] = [];
    let inFlight = 0;
    let maxConcurrent = 0;

    const run = await session(
      (requests) =>
        requests.length === 1
          ? toolRound(
              { id: "c1", name: "default_a", args: { tag: "first" } },
              { id: "c2", name: "default_b", args: { tag: "second" } },
            )
          : answer("Done."),
      {
        tools: [
          {
            name: "exec-mode-default",
            tools: [
              {
                name: "default_a",
                description: "Omitted executionMode tool A.",
                parameters: tagParameters,
                async execute(input: { tag: string }) {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  events.push(`start:${input.tag}`);
                  await yieldMacrotask();
                  events.push(`end:${input.tag}`);
                  inFlight -= 1;
                  return { output: [{ type: "text", text: `ok:${input.tag}` }] };
                },
              },
              {
                name: "default_b",
                description: "Omitted executionMode tool B.",
                parameters: tagParameters,
                async execute(input: { tag: string }) {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  events.push(`start:${input.tag}`);
                  await yieldMacrotask();
                  events.push(`end:${input.tag}`);
                  inFlight -= 1;
                  return { output: [{ type: "text", text: `ok:${input.tag}` }] };
                },
              },
            ],
          },
        ],
      },
    );

    await (await run.submit("run default tools")).wait(BACKGROUND_CONTEXT);

    expect(maxConcurrent).toBe(1);
    expect(events).toEqual([
      "start:first",
      "end:first",
      "start:second",
      "end:second",
    ]);
  });

  it("overlaps concurrent calls when all tools in the round declare executionMode: parallel", async () => {
    const events: string[] = [];
    let inFlight = 0;
    let maxConcurrent = 0;

    const run = await session(
      (requests) =>
        requests.length === 1
          ? toolRound(
              { id: "p1", name: "parallel_a", args: { tag: "first" } },
              { id: "p2", name: "parallel_b", args: { tag: "second" } },
            )
          : answer("Done."),
      {
        tools: [
          {
            name: "exec-mode-parallel",
            tools: [
              {
                name: "parallel_a",
                description: "Parallel-safe read tool A.",
                parameters: tagParameters,
                executionMode: "parallel",
                replay: "safe",
                async execute(input: { tag: string }) {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  events.push(`start:${input.tag}`);
                  await yieldMacrotask();
                  events.push(`end:${input.tag}`);
                  inFlight -= 1;
                  return { output: [{ type: "text", text: `ok:${input.tag}` }] };
                },
              },
              {
                name: "parallel_b",
                description: "Parallel-safe read tool B.",
                parameters: tagParameters,
                executionMode: "parallel",
                replay: "safe",
                async execute(input: { tag: string }) {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  events.push(`start:${input.tag}`);
                  await yieldMacrotask();
                  events.push(`end:${input.tag}`);
                  inFlight -= 1;
                  return { output: [{ type: "text", text: `ok:${input.tag}` }] };
                },
              },
            ],
          },
        ],
      },
    );

    await (await run.submit("run parallel tools")).wait(BACKGROUND_CONTEXT);

    expect(maxConcurrent).toBe(2);
    expect(events.slice(0, 2)).toEqual(["start:first", "start:second"]);
  });

  it("serializes a mixed round containing both parallel and sequential tools", async () => {
    const events: string[] = [];
    let inFlight = 0;
    let maxConcurrent = 0;

    const run = await session(
      (requests) =>
        requests.length === 1
          ? toolRound(
              { id: "m1", name: "read_fast", args: { tag: "read" } },
              { id: "m2", name: "mutate_seq", args: { tag: "write" } },
            )
          : answer("Done."),
      {
        tools: [
          {
            name: "exec-mode-mixed",
            tools: [
              {
                name: "read_fast",
                description: "Parallel read tool.",
                parameters: tagParameters,
                executionMode: "parallel",
                replay: "safe",
                async execute(input: { tag: string }) {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  events.push(`start:${input.tag}`);
                  await yieldMacrotask();
                  events.push(`end:${input.tag}`);
                  inFlight -= 1;
                  return { output: [{ type: "text", text: `ok:${input.tag}` }] };
                },
              },
              {
                name: "mutate_seq",
                description: "Sequential mutation tool.",
                parameters: tagParameters,
                executionMode: "sequential",
                async execute(input: { tag: string }) {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  events.push(`start:${input.tag}`);
                  await yieldMacrotask();
                  events.push(`end:${input.tag}`);
                  inFlight -= 1;
                  return { output: [{ type: "text", text: `ok:${input.tag}` }] };
                },
              },
            ],
          },
        ],
      },
    );

    await (await run.submit("run mixed tools")).wait(BACKGROUND_CONTEXT);

    expect(maxConcurrent).toBe(1);
    expect(events).toEqual([
      "start:read",
      "end:read",
      "start:write",
      "end:write",
    ]);
  });

  it("delivers sibling result even when another parallel call returns isError", async () => {
    const seenToolResults: string[] = [];
    let maxConcurrent = 0;
    let inFlight = 0;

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
        return requests.length === 1
          ? toolRound(
              { id: "e1", name: "failing_read", args: { tag: "fail" } },
              { id: "e2", name: "healthy_read", args: { tag: "ok" } },
            )
          : answer("Recovered.");
      },
      {
        tools: [
          {
            name: "exec-mode-partial-error",
            tools: [
              {
                name: "failing_read",
                description: "Failing parallel read.",
                parameters: tagParameters,
                executionMode: "parallel",
                async execute() {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  await yieldMacrotask();
                  inFlight -= 1;
                  return {
                    output: [{ type: "text", text: "upstream 429" }],
                    isError: true,
                  };
                },
              },
              {
                name: "healthy_read",
                description: "Healthy parallel read.",
                parameters: tagParameters,
                executionMode: "parallel",
                async execute(input: { tag: string }) {
                  inFlight += 1;
                  maxConcurrent = Math.max(maxConcurrent, inFlight);
                  await yieldMacrotask();
                  inFlight -= 1;
                  return { output: [{ type: "text", text: `healthy:${input.tag}` }] };
                },
              },
            ],
          },
        ],
      },
    );

    await (await run.submit("run parallel error resilience")).wait(BACKGROUND_CONTEXT);

    expect(maxConcurrent).toBe(2);
    expect(seenToolResults.slice(-2)).toEqual(["upstream 429", "healthy:ok"]);
  });
});
