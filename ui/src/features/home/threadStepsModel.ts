import type { ThreadEntry } from "./threadState";
import { unwrapHarnessText } from "./turnText";

export const TOOL_KINDS = new Set(["tool_call", "tool_result"]);

// ---- CAD-551: steps, refusals, and the working row's "what now" ----

/** A tool call that runs `cadence artifact put` (not text that merely names
 *  it), with or without global flags (`cadence --org x artifact put …`). Reads
 *  at most the first words, so its cost does not grow with the text. */
export function isArtifactPutCall(text: string): boolean {
  const words = text.slice(0, 1000).replace(/^\s*(?:bash:\s*)?/i, "").split(/\s+/, 24);
  if (!/^(?:\S*\/)?cadence$/i.test(words[0] ?? "")) return false;
  let flagValue = false;
  for (let i = 1; i < words.length; i++) {
    const w = words[i].toLowerCase();
    if (w === "artifact" && words[i + 1]?.toLowerCase() === "put") return true;
    if (w.startsWith("-")) flagValue = !w.includes("=");
    else if (flagValue) flagValue = false;
    else return false;
  }
  return false;
}

/** One tool call and the result that answered it (when it has). */
export interface ToolStep {
  /** The provider's `tool_use_id` when it sent one — the pair key. */
  id?: string;
  call: ThreadEntry;
  result?: ThreadEntry;
  /** The provider refused the call (a permission denial), not failed it. */
  refused: boolean;
  /** The call's result was an error — including a refusal. */
  error: boolean;
  /** One-line call summary, already redacted by the daemon. */
  summary: string;
  /** A result landed for the call. */
  done: boolean;
}

/** First line of a summary, trimmed — unwrapping `<harness>` blocks so tool
 *  step rows show the underlying diagnostic rather than the tag itself. */
export function stepSummary(text: string | null | undefined): string {
  const raw = text ?? "";
  const candidate = unwrapHarnessText(raw) ?? raw;
  const line = candidate.split("\n", 1)[0].trim();
  return line.length > 120 ? `${line.slice(0, 117)}…` : line;
}

/**
 * Fold a `tools` item's entries into call/result pairs. `tool_use_id`
 * pairs a result with its call; a result carrying NO id (an old daemon)
 * answers the earliest open call, positionally. A result whose id names
 * no call in the window — the call was paged out — stands alone at the
 * end rather than closing an unrelated open call.
 */
export function toolSteps(entries: readonly ThreadEntry[]): ToolStep[] {
  const steps: ToolStep[] = [];
  const byId = new Map<string, ToolStep>();
  const open: ToolStep[] = [];
  const lone: ToolStep[] = [];
  for (const e of entries) {
    if (e.kind === "tool_call") {
      const id = typeof e.payload?.tool_use_id === "string" ? e.payload.tool_use_id : undefined;
      const step: ToolStep = {
        id,
        call: e,
        refused: false,
        error: false,
        summary: stepSummary(e.text),
        done: false,
      };
      steps.push(step);
      if (id) byId.set(id, step);
      open.push(step);
      continue;
    }
    if (e.kind !== "tool_result") continue;
    const id = typeof e.payload?.tool_use_id === "string" ? e.payload.tool_use_id : undefined;
    let step = (id && byId.get(id)) || undefined;
    if (step?.done) step = undefined;
    if (!step && !id) step = open.find((s) => !s.done);
    const refused = e.payload?.refused === true;
    const error = e.payload?.is_error === true;
    if (!step) {
      lone.push({
        call: e,
        result: e,
        refused,
        error,
        summary: stepSummary(e.text),
        done: true,
      });
      continue;
    }
    step.result = e;
    step.done = true;
    step.refused = refused;
    step.error = error;
  }
  return lone.length ? [...steps, ...lone] : steps;
}

/**
 * The tool call still awaiting its result at the thread's tail — the
 * working row's live "step" line. Results pair with calls in order, so
 * the tail is either an open `tool_call` (returned) or something that
 * ends the tool run — `tool_result`, text, a new message — and there is
 * no step in flight (null).
 */
export function openStep(entries: ThreadEntry[]): ThreadEntry | null {
  let i = entries.length - 1;
  while (i >= 0 && TOOL_KINDS.has(entries[i].kind)) i--;
  const tail = entries.slice(i + 1);
  if (!tail.length) return null;
  const steps = toolSteps(tail);
  const open = steps.filter((s) => !s.done && s.call.kind === "tool_call");
  return open.length ? open[open.length - 1].call : null;
}

const EPIC_ID = /[A-Z][A-Z0-9]{0,9}-\d+/;
const EPIC_JSON = new RegExp(`"epic"\\s*:\\s*"(${EPIC_ID.source})"`);
const PLAN_VERB = /\bplan (?:propose[ds]?|show|approve|reject)\b/;
const EPIC_WORD = new RegExp(`\\b(${EPIC_ID.source})\\b`, "g");

/** The epic a `plan propose|show|approve|reject … X-1` command names: on each
 *  line, the first epic id after the first plan verb. One verb search and one
 *  id search per line, so the cost is linear in the text. */
function planCommandEpic(text: string): string | null {
  for (const line of text.split("\n")) {
    const verb = PLAN_VERB.exec(line);
    if (!verb) continue;
    EPIC_WORD.lastIndex = verb.index + verb[0].length;
    const epic = EPIC_WORD.exec(line);
    if (epic) return epic[1];
  }
  return null;
}
const PLAN_TICKETS = /"tickets"\s*:\s*\[/;
const PLAN_BLOCK = /"plan"\s*:\s*\{/;
const PLAN_PROSE = new RegExp(`\\b[Pp]lan (${EPIC_ID.source})\\b`);

/**
 * The plan epic an entry points at, if any: a payload `epic`, an
 * `"epic": "X-1"` in a plan-shaped tool result, a `plan propose|show|approve …
 * X-1` command, or "plan X-1" in prose. The thread shows each plan's
 * card once, at its first mention.
 */
export function planRef(entry: ThreadEntry): string | null {
  const epic = entry.payload?.epic;
  if (typeof epic === "string" && new RegExp(`^${EPIC_ID.source}$`).test(epic)) return epic;
  if (entry.role === "operator") return null;
  const text = entry.text ?? "";
  // `"epic"` alone is not a plan (`epic stage` prints `{"epic","stage"}`):
  // only a plan-shaped payload — `plan propose`'s `tickets` list or
  // `plan show`'s `plan` block — counts.
  const planShaped = PLAN_TICKETS.test(text) || PLAN_BLOCK.test(text);
  return (
    (planShaped ? EPIC_JSON.exec(text)?.[1] : null) ??
    (TOOL_KINDS.has(entry.kind) ? planCommandEpic(text) : null) ??
    PLAN_PROSE.exec(text)?.[1] ??
    null
  );
}
