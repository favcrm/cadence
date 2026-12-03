import { isContextOverflow } from "@earendil-works/pi-ai/utils/overflow";
import { isRetryableAssistantError } from "@earendil-works/pi-ai/utils/retry";
import type { EntryRecord } from "@earendil-works/pi-durable";
import {
  BOARD_MESSAGE_KIND,
  BOARD_REMINDER_KIND,
  type ThreadEntry,
  type ThreadProjection,
} from "./contract.ts";
import { IMAGE_INPUT_UNAVAILABLE } from "./image-limits.ts";
import { CONTEXT_BUDGET_EXCEEDED_TEXT } from "./model.ts";
import { appPayload, parseEntryAppScope } from "./operation-scope.ts";

/** The private engine's default retry.maxRetries: attempts 1..3 retry. */
const PI_MAX_RETRIES = 3;

const word = (alternatives: string) =>
  new RegExp(`(?<![a-z0-9])(?:${alternatives})(?![a-z0-9])`, "i");
const TIMEOUT = /timed?.?out|timeout|deadline.?exceeded/i;
const UNREACHABLE =
  /connection.?(?:refused|reset|lost|error)|network.?error|(?:temporarily.?)?unavailable|upstream.?(?:connect|request.?failed)/i;
const UNREACHABLE_STATUS = word("502|503|504");
const BUSY = /rate.?limit|too many requests|overloaded|server.?busy/i;
const BUSY_STATUS = word("429");
const REFUSED = /refused|forbidden|unauthori[sz]ed|denied/i;
const REFUSED_STATUS = word("401|402|403");
// The gateway's tool-call messages carry no code to the runtime, so match the
// distinguishing words and let the sentence around them change.
const TOOL_CALL = /tool.?call/i;
const TOOL_CALL_OUTPUT_LIMIT = /output.?(?:limit|space|token)/i;
const TOOL_CALL_TOO_LARGE = /larger|too.?(?:large|big)|supported.?limit/i;

/** Classify private provider text; never expose its URLs, keys or diagnostics. */
export function failedTurnReason(errorMessage: string | undefined): string {
  const raw = errorMessage ?? "";
  if (raw.includes("billing_unavailable")) return "billing_unavailable";
  if (raw.includes(IMAGE_INPUT_UNAVAILABLE))
    return "The selected model cannot read images.";
  if (TIMEOUT.test(raw)) return "The model request timed out.";
  if (UNREACHABLE.test(raw) || UNREACHABLE_STATUS.test(raw))
    return "The model service could not be reached.";
  if (BUSY.test(raw) || BUSY_STATUS.test(raw))
    return "The model is busy right now.";
  if (REFUSED.test(raw) || REFUSED_STATUS.test(raw))
    return "The model request was refused.";
  if (TOOL_CALL.test(raw)) {
    if (TOOL_CALL_OUTPUT_LIMIT.test(raw))
      return "The model ran out of output space while writing a tool call. Ask for the content in smaller parts.";
    if (TOOL_CALL_TOO_LARGE.test(raw))
      return "The model wrote a tool call that was too large. Ask for the content in smaller parts.";
  }
  return "The model request failed.";
}

export type PiMessage = NonNullable<EntryRecord["model"]>[number];

/**
 * Retry/compaction errors stay hidden until their outcome is known. A stream
 * must never emit a failure entry that a subsequent successful retry removes.
 */
export function terminalError(messages: readonly PiMessage[], index: number): boolean {
  const message = messages[index];
  if (message?.role !== "assistant" || message.stopReason !== "error")
    return false;
  const next = messages[index + 1];
  if (next !== undefined) return next.role === "user";
  if (isRetryableAssistantError(message)) {
    let failures = 0;
    for (let i = index; i >= 0; i--) {
      const earlier = messages[i];
      if (earlier?.role !== "assistant" || earlier.stopReason !== "error")
        break;
      failures += 1;
    }
    return failures > PI_MAX_RETRIES;
  }
  return !isContextOverflow(message);
}

/** One line for the trace's tool row; never the full argument JSON. */
function toolCallText(name: string, args: Record<string, unknown>): string {
  for (const key of ["command", "cmd", "path", "query", "url"]) {
    const value = args[key];
    if (typeof value === "string" && value.trim() !== "")
      return `${name}: ${value}`;
  }
  const json = JSON.stringify(args);
  return json === undefined || json === "{}" ? name : `${name} ${json}`;
}

/** A message's recorded time, or nothing: a time is never invented. */
function createdAt(timestamp: unknown): { created: string } | Record<string, never> {
  return typeof timestamp === "number" && Number.isFinite(timestamp) && timestamp > 0
    ? { created: new Date(timestamp).toISOString() }
    : {};
}

type BudgetProof = (entry: EntryRecord, message: string | undefined) => boolean;

/**
 * The entries every thread read reports: the engine's mapping, then the host's
 * projection when it has one, so a paged read and both stream paths agree.
 */
export function projectedThreadEntries(
  records: readonly EntryRecord[],
  includeThinking: boolean,
  project?: ThreadProjection,
  budgetProof?: BudgetProof,
  settledBudgetProof?: BudgetProof,
): ThreadEntry[] {
  const entries = threadEntries(records, includeThinking, budgetProof, settledBudgetProof);
  return project ? [...project(entries)] : entries;
}

/** The engine's reset record: earlier entries leave the model's context, not storage. */
export const RESET_KIND = "pi.reset";

/** The engine's compaction record: a summary for the model, not a message anyone sent. */
export const COMPACTION_KIND = "pi.compaction";

/** Where a reset falls among the messages: it settles an error before it. */
const RESET_BOUNDARY = { role: "user", content: "", timestamp: 0 } as PiMessage;

/** Shown where a conversation started over. */
export const FRESH_START_TEXT =
  "Started fresh. The assistant no longer uses the messages above.";

/** How many records one history read asks the engine for. */
const HISTORY_PAGE = 500;

/** One scan of a conversation's stored records, as the engine pages them. */
export type EntryScan<C> = (
  cursor: C | undefined,
  limit: number,
) => Promise<{ readonly items: readonly EntryRecord[]; readonly next?: C }>;

/**
 * Every stored record, oldest first. The board reads this, not the active
 * context: a thread's `seq` is the position in this list, so it must not restart
 * when a reset or a compaction narrows what the model sees. An open stream and
 * the board's merge both rely on `seq` only ever growing.
 */
export async function readAllRecords<C>(scan: EntryScan<C>): Promise<EntryRecord[]> {
  const records: EntryRecord[] = [];
  let cursor: C | undefined;
  do {
    const page = await scan(cursor, HISTORY_PAGE);
    records.push(...page.items);
    cursor = page.next;
  } while (cursor !== undefined);
  return records;
}

function projectEntrySlice(
  records: readonly EntryRecord[],
  includeThinking: boolean,
  budgetProof?: BudgetProof,
  settledBudgetProof?: BudgetProof,
  seqOffset = 0,
  initialPreviousEntry?: ThreadEntry,
): ThreadEntry[] {
  const entries: ThreadEntry[] = [];
  const visible = records.filter((record) => record.kind !== COMPACTION_KIND);
  const all = visible.flatMap((record) =>
    record.kind === RESET_KIND
      ? [RESET_BOUNDARY, ...(record.model ?? [])]
      : (record.model ?? []),
  );
  let position = -1;
  for (const record of visible) {
    if (record.kind === RESET_KIND) {
      position += 1;
      // A reset with nothing before it, or right after another, marks nothing.
      const previous = entries.at(-1) ?? initialPreviousEntry;
      if (
        previous !== undefined &&
        !(previous.role === "system" && previous.text === FRESH_START_TEXT)
      ) {
        entries.push({
          seq: seqOffset + entries.length + 1,
          role: "system",
          kind: "message",
          text: FRESH_START_TEXT,
        });
      }
    }
    const data = record.data;
    if (record.kind === BOARD_REMINDER_KIND) {
      if (
        data !== null &&
        typeof data === "object" &&
        !Array.isArray(data) &&
        typeof data.messageId === "string" &&
        typeof data.text === "string"
      ) {
        entries.push({
          seq: seqOffset + entries.length + 1,
          role: "system",
          kind: "reminder",
          text: data.text,
          message: data.messageId,
          ...createdAt(data.timestamp),
        });
      }
      continue;
    }
    const messageId =
      record.kind === BOARD_MESSAGE_KIND &&
      data !== null &&
      typeof data === "object" &&
      !Array.isArray(data) &&
      typeof data.messageId === "string"
        ? data.messageId
        : undefined;
    // The app scope travels with the stored entry, so a reconnect, a rebuild
    // and a replayed retry all project the envelope the operation was admitted
    // with, never a scope re-derived from the caller. A stored scope that does
    // not validate fails the read: serving the entry without it would present
    // an operation as Home, which is a silent weakening of its envelope.
    // Only a row whose `data` is an object can claim a scope: a stored row
    // with any other `data` is rendered as it was before scopes existed, and
    // its execution path (`operationAppScope`) stays strict and refuses it.
    const app =
      data !== null && typeof data === "object" && !Array.isArray(data)
        ? parseEntryAppScope(record.kind, data)
        : null;
    // The board's own operator-entry payload carries the verified binding as
    // `{install_id, context_id?}`, which is what its retry sends back.
    const payload = app === null ? undefined : { app: appPayload(app) };
    for (const message of record.model ?? []) {
      position += 1;
      // Tool results live in their own message, paired to the assistant tool
      // call by id. The board's tools group consumes both kinds; mapping them
      // here keeps the result out of a standalone system/Details row.
      if (message.role === "toolResult") {
        const text = message.content
          .flatMap((part) => (part.type === "text" ? [part.text] : []))
          .join("\n")
          .trim();
        entries.push({
          seq: seqOffset + entries.length + 1,
          role: "agent",
          kind: "tool_result",
          text,
          ...createdAt(message.timestamp),
          payload: {
            tool_use_id: message.toolCallId,
            ...(message.isError ? { is_error: true as const } : {}),
          },
        });
        continue;
      }
      const parts =
        typeof message.content === "string"
          ? [{ type: "text" as const, text: message.content }]
          : message.content;
      const operator = message.role === "user";
      const agent = message.role === "assistant";
      // A completed response is distinct from a tool turn. The board's answer
      // kind is the presentation contract: mark only the last text part of a
      // terminal response, leaving earlier text as commentary.
      const terminal =
        agent &&
        (message.stopReason === "stop" || message.stopReason === "length");
      const textCount = parts.filter(
        (part) => part.type === "text" && part.text.trim().length > 0,
      ).length;
      let textSeen = 0;
      for (const part of parts) {
        if (part.type === "thinking") {
          if (!includeThinking || part.thinking.trim().length === 0) continue;
          entries.push({
            seq: seqOffset + entries.length + 1,
            role: "agent",
            kind: "thinking",
            text: part.thinking.trim(),
            ...createdAt(message.timestamp),
            ...(part.redacted === true
              ? { payload: { redacted: true as const } }
              : {}),
          });
          continue;
        }
        if (part.type === "toolCall") {
          entries.push({
            seq: seqOffset + entries.length + 1,
            role: "agent",
            kind: "tool_call",
            text: toolCallText(
              part.name,
              part.arguments as Record<string, unknown>,
            ),
            ...createdAt(message.timestamp),
            payload: { tool_use_id: part.id },
          });
          continue;
        }
        if (part.type !== "text" || part.text.trim().length === 0) continue;
        textSeen += 1;
        const final = agent && terminal && textSeen === textCount;
        entries.push({
          seq: seqOffset + entries.length + 1,
          role: operator ? "operator" : agent ? "agent" : "system",
          kind: agent ? (final ? "turn_result" : "assistant_text") : "message",
          text: part.text,
          ...createdAt(message.timestamp),
          ...(operator && messageId !== undefined
            ? { message: messageId }
            : {}),
          ...(operator && payload !== undefined ? { payload } : {}),
        });
      }
      if (!agent) continue;
      // Reasoning can consume the entire output limit before any answer text.
      const outputLimitWithoutAnswer =
        message.stopReason === "length" && textCount === 0;
      if (
        outputLimitWithoutAnswer ||
        terminalError(all, position) ||
        (message.stopReason === "error" &&
          all[position + 1] === undefined &&
          settledBudgetProof?.(record, message.errorMessage) === true)
      ) {
        entries.push({
          seq: seqOffset + entries.length + 1,
          role: "agent",
          kind: "turn_result",
          text: "",
          ...createdAt(message.timestamp),
          payload: {
            status: "failed",
            error: outputLimitWithoutAnswer
              ? "The model reached its output limit before answering. Split the task and try again."
              : budgetProof?.(record, message.errorMessage)
                ? CONTEXT_BUDGET_EXCEEDED_TEXT
                : failedTurnReason(message.errorMessage),
          },
        });
      }
    }
  }
  return entries;
}

/**
 * Find the largest record prefix whose projected entries can never change when
 * future records append: ends right after a record whose last message in `all`
 * is neither an assistant error (which `terminalError`/`settledBudgetProof`
 * revisit) nor absent.
 */
function settledRecordPrefixCount(records: readonly EntryRecord[]): number {
  for (let i = records.length - 1; i >= 0; i--) {
    const record = records[i]!;
    if (record.kind === COMPACTION_KIND) continue;
    const lastMessage = record.model?.at(-1);
    if (lastMessage === undefined) {
      if (record.kind === RESET_KIND) return i + 1;
      continue;
    }
    if (lastMessage.role !== "assistant" || lastMessage.stopReason !== "error") {
      return i + 1;
    }
  }
  return 0;
}

/**
 * Incremental base-entry projector for append-only stored conversation records.
 * Keeps the settled prefix cached so steady-state updates only project the tail.
 */
export class IncrementalTranscript {
  private settledRecordCount = 0;
  private settledEntries: ThreadEntry[] = [];

  constructor(private readonly includeThinking: boolean) {}

  reset(): void {
    this.settledRecordCount = 0;
    this.settledEntries = [];
  }

  project(
    records: readonly EntryRecord[],
    budgetProof?: BudgetProof,
    settledBudgetProof?: BudgetProof,
  ): ThreadEntry[] {
    if (records.length < this.settledRecordCount) this.reset();
    const nextSettled = settledRecordPrefixCount(records);
    if (nextSettled > this.settledRecordCount) {
      const newlySettled = projectEntrySlice(
        records.slice(this.settledRecordCount, nextSettled),
        this.includeThinking,
        budgetProof,
        settledBudgetProof,
        this.settledEntries.length,
        this.settledEntries.at(-1),
      );
      this.settledEntries.push(...newlySettled);
      this.settledRecordCount = nextSettled;
    }
    if (this.settledRecordCount === records.length) {
      return [...this.settledEntries];
    }
    const tailEntries = projectEntrySlice(
      records.slice(this.settledRecordCount),
      this.includeThinking,
      budgetProof,
      settledBudgetProof,
      this.settledEntries.length,
      this.settledEntries.at(-1),
    );
    return [...this.settledEntries, ...tailEntries];
  }
}

/**
 * Map the engine's committed records, including durable input metadata, into
 * the board's entries.
 *
 * Message identity is stored alongside the input, never inferred from its
 * text. Thinking is an owner view: a caller that does not ask for it gets
 * none, redacted or not.
 */
export function threadEntries(
  records: readonly EntryRecord[],
  includeThinking: boolean,
  budgetProof?: BudgetProof,
  settledBudgetProof?: BudgetProof,
): ThreadEntry[] {
  return projectEntrySlice(
    records,
    includeThinking,
    budgetProof,
    settledBudgetProof,
  );
}
