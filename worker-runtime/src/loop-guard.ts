import {
  AssistantEntry,
  CompactionEntry,
  GenerationTask,
  ResetEntry,
  ToolResultEntry,
  ToolTask,
  hook,
  type Cursor,
  type Extension,
  type ToolExecutionResult,
} from "@earendil-works/pi-durable";
import type { Validator } from "@earendil-works/pi-schema";
import { HOST_TOOL_FAILURE_REASON_KEY, isToolFailureReasonCode, type RuntimeTool, type RuntimeTools } from "./contract.ts";
import { compileToolValidator } from "./engine.ts";

export const DEFAULT_LOOP_GUARD_LIMIT = 4;
export const DEFAULT_ERROR_LOOP_LIMIT = 3;
export const LOOP_GUARD_WARNING_CODE = "loop_guard_warning";

interface ToolLoopState {
  fingerprint: string;
  count: number;
}

interface ErrorLoopState {
  toolName: string;
  signature: string;
  count: number;
  sample: string;
}

function normalizeErrorSignature(message: string): string {
  const firstLine =
    message
      .split("\n")
      .map((line) => line.trim())
      .find((line) => line !== "") ?? "";
  return firstLine
    .replace(/^\[error\]\s*/i, "")
    .replace(/\/\d+(?=\/|$|:|\s)/g, "/#")
    .replace(/\s+/g, " ")
    .trim()
    .toLowerCase()
    .slice(0, 160);
}

function extractToolError(
  result: ToolExecutionResult,
): { message: string; blocked: boolean } | null {
  const errorDiag = result.diagnostics?.find((d) => d.severity === "error");
  if (errorDiag) {
    return { message: errorDiag.message, blocked: errorDiag.code === "blocked" };
  }
  if (!result.isError) return null;
  const textPart = result.output?.find((part) => part.type === "text");
  const text = textPart && "text" in textPart ? String(textPart.text) : "";
  return { message: text.trim() || "tool_error", blocked: false };
}

/**
 * Deterministic key-sorted JSON serialization for comparing tool arguments
 * regardless of property insertion order or circular references.
 */
export function stableJson(value: unknown, seen = new WeakSet<object>()): string {
  if (value === null) return "null";
  if (value === undefined) return "undefined";
  const kind = typeof value;
  if (kind === "boolean" || kind === "string") return JSON.stringify(value);
  if (kind === "number") return Number.isFinite(value) ? JSON.stringify(value) : "null";
  if (kind === "bigint") return JSON.stringify(value.toString());
  if (kind !== "object") return "null";

  const obj = value as object;
  if (seen.has(obj)) return '"[Circular]"';
  seen.add(obj);
  try {
    const maybeToJson = (value as { toJSON?: unknown }).toJSON;
    if (typeof maybeToJson === "function") {
      return stableJson(maybeToJson.call(value), seen);
    }
    if (Array.isArray(value)) {
      const items = value.map((item) =>
        item === undefined || typeof item === "function" || typeof item === "symbol"
          ? "null"
          : stableJson(item, seen),
      );
      return `[${items.join(",")}]`;
    }
    const record = value as Record<string, unknown>;
    const keys = Object.keys(record).sort();
    const entries: string[] = [];
    for (const key of keys) {
      const prop = record[key];
      if (prop === undefined || typeof prop === "function" || typeof prop === "symbol") continue;
      entries.push(`${JSON.stringify(key)}:${stableJson(prop, seen)}`);
    }
    return `{${entries.join(",")}}`;
  } finally {
    seen.delete(obj);
  }
}

/**
 * Stops repeated identical `(toolName, args)` invocations AND repeated same-tool
 * consecutive errors (even with slightly varied parameters) within a turn so a
 * stalled model pivots or explains the blocker.
 */
export class LoopGuard {
  private readonly states = new Map<string, ToolLoopState>();
  private readonly errorStates = new Map<string, ErrorLoopState>();
  private readonly limit: number;
  private readonly errorLimit: number;

  constructor(limit = DEFAULT_LOOP_GUARD_LIMIT, errorLimit = DEFAULT_ERROR_LOOP_LIMIT) {
    this.limit = Math.max(1, Math.floor(limit));
    this.errorLimit = Math.max(1, Math.floor(errorLimit));
  }

  record(
    conversationKey: string | number | undefined,
    toolName: string,
    args: unknown,
  ): string | undefined {
    const key = String(conversationKey ?? "default");
    const prevErr = this.errorStates.get(key);
    if (prevErr) {
      if (prevErr.toolName !== toolName) {
        this.errorStates.delete(key);
      } else if (prevErr.count >= this.errorLimit) {
        return `Loop guard stopped repeated failing '${toolName}' calls (${prevErr.count} consecutive identical errors: ${prevErr.sample}). Fix the failing parameter or root cause, switch to a different tool or skill, or explain the blocker to the user.`;
      }
    }
    const fingerprint = `${toolName}\0${stableJson(args)}`;
    const prev = this.states.get(key);
    if (prev && prev.fingerprint === fingerprint) {
      prev.count += 1;
      if (prev.count > this.limit) {
        return `Loop guard stopped repeated '${toolName}' call (${prev.count} consecutive identical attempts). Change parameters, switch to a different tool or skill, or explain the blocker to the user.`;
      }
      return undefined;
    }
    this.states.set(key, { fingerprint, count: 1 });
    return undefined;
  }

  recordResult(
    conversationKey: string | number | undefined,
    toolName: string,
    result: ToolExecutionResult,
  ): { warn?: string } {
    const key = String(conversationKey ?? "default");
    const err = extractToolError(result);
    if (!err) {
      this.errorStates.delete(key);
      return {};
    }
    if (err.blocked) {
      return {};
    }
    const signature = `${toolName}\0${normalizeErrorSignature(err.message)}`;
    const prev = this.errorStates.get(key);
    if (prev && prev.signature === signature) {
      prev.count += 1;
      prev.sample = err.message.trim().slice(0, 160);
      if (prev.count >= this.errorLimit) {
        return {
          warn: `Repeated failure (${prev.count} consecutive identical errors) on '${toolName}'. Do not retry with minor rewording — fix the missing or invalid input, switch approach, or explain the issue to the user.`,
        };
      }
      return {};
    }
    this.errorStates.set(key, {
      toolName,
      signature,
      count: 1,
      sample: err.message.trim().slice(0, 160),
    });
    return {};
  }

  reset(conversationKey?: string | number): void {
    if (conversationKey === undefined) {
      this.states.clear();
      this.errorStates.clear();
      return;
    }
    const key = String(conversationKey);
    this.states.delete(key);
    this.errorStates.delete(key);
  }
}

function schemaRejected(diagnostics: ToolExecutionResult["diagnostics"]): boolean {
  return diagnostics?.some((d) => d.severity === "error" && d.code === "invalid_arguments") === true;
}

/** Read committed rounds, so a recovery or a call to another tool does not reset the budget. */
function retryInvalidInputOnce(names: ReadonlySet<string>) {
  return hook(GenerationTask, {
    async afterTools(assistant, results, api, context) {
      const entry = await api.entry(AssistantEntry, assistant, context);
      const message = entry?.model?.[0];
      if (
        message?.role !== "assistant" ||
        !message.content.some((part) => part.type === "toolCall" && names.has(part.name))
      ) return;

      const refused = new Set<string>();
      for (const result of results) {
        const stored = await api.entry(ToolResultEntry, result, context);
        const output = stored?.model?.[0];
        if (
          stored &&
          output?.role === "toolResult" &&
          output.isError &&
          names.has(output.toolName) &&
          schemaRejected(stored.data.diagnostics)
        ) refused.add(output.toolName);
      }
      if (refused.size === 0) return;

      const succeeded = new Set<string>();
      const priorRefusals = new Set<string>();
      let cursor: Cursor | undefined;
      do {
        const page = await api.entries({ maxEntryId: assistant, order: "descending" }, 32, cursor, context);
        for (const previous of page.items) {
          if (previous.kind === ResetEntry.kind) return;
          const output = previous.model?.[0];
          if (output?.role === "user" && previous.kind !== CompactionEntry.kind) return;
          if (output?.role === "assistant") {
            // Group by model round, not completion order. Only a clean
            // success in a separate round retires the previous refusal.
            for (const name of priorRefusals)
              if (refused.has(name)) return { stop: true } as const;
            for (const name of succeeded) refused.delete(name);
            if (refused.size === 0) return;
            succeeded.clear();
            priorRefusals.clear();
          } else if (
            output?.role === "toolResult" &&
            ToolResultEntry.is(previous) &&
            refused.has(output.toolName)
          ) {
            if (!output.isError) succeeded.add(output.toolName);
            else if (schemaRejected(previous.data.diagnostics)) priorRefusals.add(output.toolName);
          }
        }
        cursor = page.next;
      } while (cursor !== undefined);
    },
  });
}

/**
 * Pi `ToolTask` hook installed after `intentGuard` so policy/authority refusals
 * always win before loop detection runs.
 */
export function loopGuardExtension(guard: LoopGuard, groups: readonly RuntimeTools[] = []): Extension {
  const bounded = new Set<string>();
  const reasonTools = new Map<string, RuntimeTool>();
  const validators = new Map<string, Validator>();
  for (const group of groups)
    for (const tool of group.tools ?? []) {
      if (tool.retryInvalidInputOnce) bounded.add(tool.name);
      if (tool.schemaFailureReason) reasonTools.set(tool.name, tool);
    }
  function schemaReason(name: string, input: unknown): string {
    const tool = reasonTools.get(name);
    if (!tool?.schemaFailureReason) return "invalid_input";
    try {
      let validator = validators.get(name);
      if (!validator) {
        validator = compileToolValidator(tool);
        validators.set(name, validator);
      }
      const validation = validator.validate(input);
      const error = validation.ok ? undefined : validation.errors[0];
      if (!error) return "invalid_input";
      const reason = tool.schemaFailureReason(error.path, error.keyword);
      return isToolFailureReasonCode(reason) ? reason : "invalid_input";
    } catch {
      return "invalid_input";
    }
  }
  return {
    name: "hosted-loop-guard",
    hooks: [
      hook(ToolTask, {
        beforeTool: (call, api) => {
          const block = guard.record(api.conversationId, call.name, call.arguments);
          return block ? { block } : undefined;
        },
        afterTool: (call, result, api) => {
          // Pi rejects malformed arguments before beforeTool or execute. Tag
          // that typed engine diagnostic, never text or model-supplied values.
          const tagged =
            result.isError && schemaRejected(result.diagnostics)
              ? { ...result, details: { [HOST_TOOL_FAILURE_REASON_KEY]: schemaReason(call.name, call.arguments) } }
              : undefined;
          const outcome = guard.recordResult(api.conversationId, call.name, result);
          if (!outcome.warn) return tagged;
          return {
            ...(tagged ?? result),
            diagnostics: [
              ...(result.diagnostics ?? []),
              { severity: "warn", code: LOOP_GUARD_WARNING_CODE, message: outcome.warn },
            ],
          };
        },
      }),
      ...(bounded.size === 0 ? [] : [retryInvalidInputOnce(bounded)]),
    ],
  };
}
