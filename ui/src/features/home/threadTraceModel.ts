import { carriesSecret } from "../app-shell/chat/directive";
import { isCardItem, toolSteps, type ThreadEntry, type ThreadItem, type ToolStep } from "./thread";
import { formatStepDuration, formatTraceSummary, stepCarriesSecret, stepDisplay, stepGroupKey } from "./turnText";

/**
 * The one renderer for master-thread entries (CAD-1029). Home renders at
 * "full"; a narrower host (the app-shell chat pane) uses "compact", which
 * only swaps avatar size, body text, bubble width and the step indent.
 */
export type Density = "full" | "compact";

export function time(created: string | null | undefined): string {
  if (!created) return "";
  const d = new Date(created);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
}

export type ToolRenderEntry =
  | { kind: "single"; key: string; step: ToolStep }
  | { kind: "group"; key: string; groupKey: string; steps: ToolStep[] };

export function groupToolSteps(steps: ToolStep[]): ToolRenderEntry[] {
  const out: ToolRenderEntry[] = [];
  let run: ToolStep[] = [];
  let runKey = "";
  const flush = () => {
    if (run.length === 1) {
      const s = run[0]!;
      out.push({ kind: "single", key: s.id ?? `s${s.call.seq}`, step: s });
    } else if (run.length > 1) {
      out.push({ kind: "group", key: `g-${run[0]!.id ?? run[0]!.call.seq}`, groupKey: runKey, steps: run });
    }
    run = [];
    runKey = "";
  };
  for (const s of steps) {
    if (s.call.kind !== "tool_call") {
      flush();
      out.push({ kind: "single", key: s.id ?? `s${s.call.seq}`, step: s });
      continue;
    }
    const key = stepGroupKey(s.call.text, s.summary);
    if (run.length > 0 && key !== runKey) flush();
    runKey = key;
    run.push(s);
  }
  flush();
  return out;
}

// ---- Home's one assistant turn -------------------------------------------
// The revamp groups the RENDER, not the data: `threadItems` stays flat for
// the canvas feed, the working state and the window, and `threadRuns` only
// says which contiguous items paint as one turn. A turn is one quiet head,
// one folded trace (reasoning / worker notes / tool runs), the answer on its
// own surface, then the artifact cards it produced.

/** An entry stamp (ISO string) as epoch ms, or null. */
export function stampMs(created: string | null | undefined): number | null {
  if (!created) return null;
  const ms = Date.parse(created);
  return Number.isFinite(ms) ? ms : null;
}

/** The line after the trace title: natural-English summary of up to three
 *  distinct tools the turn used (folding `find_tools` counts). Never note
 *  text and never arguments: both stay in the open trace, because a closed
 *  summary is on screen for anyone to read. */
export function traceDigest(trace: ThreadItem[], t: (english: string) => string): { summary: string; errors: number } {
  let errors = 0;
  const items: { groupKey: string; verb: string }[] = [];
  for (const item of trace) {
    if (item.type !== "tools") continue;
    for (const step of toolSteps(item.entries)) {
      if (step.error) errors += 1;
      if (step.call.kind !== "tool_call") continue;
      const secret = stepCarriesSecret(step);
      const info = stepDisplay(step.call.text, step.summary, t, secret);
      if (info.verb !== "") items.push({ groupKey: info.groupKey, verb: info.verb });
    }
  }
  return { summary: formatTraceSummary(items, t), errors };
}

export interface LiveStepRow {
  readonly key: string;
  readonly label: string;
  readonly status: "running" | "done" | "error" | "refused";
  readonly dur: string | null;
}

export const EMPTY_ACTIVE_STEPS: readonly LiveStepRow[] = [];

export function formatLiveStepLabel(step: ToolStep, t: (english: string) => string): string {
  const info = stepDisplay(step.call.text, step.summary, t, false);
  if (info.known) {
    return info.subject ? `${info.verb} · ${info.subject}` : info.verb;
  }
  return `${t("Running")} ${info.verb.charAt(0).toLowerCase()}${info.verb.slice(1)}`;
}

/** Active round steps shown under the collapsed trace head while tools are in flight.
 *  In multi-step parallel rounds, completed siblings remain in place with status/duration
 *  so rows never pop upward while slower siblings finish. Secret-bearing steps are omitted. */
export function activeRoundSteps(trace: ThreadItem[], t: (english: string) => string): readonly LiveStepRow[] {
  for (let i = trace.length - 1; i >= 0; i--) {
    const item = trace[i];
    if (item.type === "tools") {
      const steps = toolSteps(item.entries);
      const byCallSeq = new Map<number, ToolStep>();
      const byResultSeq = new Map<number, ToolStep>();
      for (const step of steps) {
        byCallSeq.set(step.call.seq, step);
        if (step.result) byResultSeq.set(step.result.seq, step);
      }
      const openCalls = new Set<ToolStep>();
      let wave: ToolStep[] = [];
      for (const entry of item.entries) {
        if (entry.kind === "tool_call") {
          const step = byCallSeq.get(entry.seq);
          if (!step) continue;
          if (openCalls.size === 0) wave = [];
          wave.push(step);
          openCalls.add(step);
        } else if (entry.kind === "tool_result") {
          const step = byResultSeq.get(entry.seq);
          if (step) openCalls.delete(step);
        }
      }
      const visible = wave.filter((step) => step.call.kind === "tool_call" && !stepCarriesSecret(step));
      if (!visible.some((step) => !step.done)) return EMPTY_ACTIVE_STEPS;
      if (visible.length === 1) {
        const only = visible[0]!;
        return [{
          key: only.id ?? `call-${only.call.seq}`,
          label: `${formatLiveStepLabel(only, t)}…`,
          status: "running",
          dur: null,
        }];
      }
      return visible.map((step) => {
        const status: LiveStepRow["status"] = !step.done
          ? "running"
          : step.refused
            ? "refused"
            : step.error
              ? "error"
              : "done";
        const dur = step.done && step.result
          ? formatStepDuration(stampMs(step.call.created), stampMs(step.result.created), t)?.label ?? null
          : null;
        return {
          key: step.id ?? `call-${step.call.seq}`,
          label: formatLiveStepLabel(step, t),
          status,
          dur,
        };
      });
    }
    if (item.type === "thinking" || item.type === "commentary") return EMPTY_ACTIVE_STEPS;
  }
  return EMPTY_ACTIVE_STEPS;
}

export type TurnTraceItem = Extract<ThreadItem, { type: "thinking" | "tools" | "commentary" }>;

export type TurnTimelineSegment =
  | { kind: "commentary"; key: string; entry: ThreadEntry }
  | { kind: "trace"; key: string; items: TurnTraceItem[] };

/** Build an append-only chronological timeline for a turn so pre-tool prose
 *  never shrinks or vanishes when a tool round starts, and consecutive
 *  thinking/tools items stay folded in one .turntrace disclosure per round. */
export function buildTurnTimeline(
  items: ThreadItem[],
  allowLegacy: boolean,
  running: boolean,
): {
  segments: TurnTimelineSegment[];
  toolEntries: ThreadEntry[];
  shown: Extract<ThreadItem, { type: "answer" | "commentary" }> | null;
  legacy: Extract<ThreadItem, { type: "commentary" }> | null;
  artifacts: ThreadItem[];
} {
  const answer = items.find((item): item is Extract<ThreadItem, { type: "answer" }> => item.type === "answer");
  const artifacts = items.filter(isCardItem);
  const lastNote = [...items].reverse().find((item) => !isCardItem(item));
  const legacyNote =
    allowLegacy && !answer && !running && lastNote?.type === "commentary" ? lastNote : null;
  const shown = answer ?? legacyNote;

  const segments: TurnTimelineSegment[] = [];
  const toolEntries: ThreadEntry[] = [];
  let traceBuffer: TurnTraceItem[] = [];
  let pendingOpeningThinking: Extract<ThreadItem, { type: "thinking" }>[] = [];

  const flushTrace = () => {
    if (traceBuffer.length === 0) return;
    segments.push({ kind: "trace", key: traceBuffer[0]!.key, items: traceBuffer });
    traceBuffer = [];
  };

  let lastToolsIdx = -1;
  for (let idx = items.length - 1; idx >= 0; idx -= 1) {
    if (items[idx]!.type === "tools") {
      lastToolsIdx = idx;
      break;
    }
  }

  for (let idx = 0; idx < items.length; idx += 1) {
    const item = items[idx]!;
    if (isCardItem(item) || item === shown) continue;
    if (item.type === "thinking") {
      if (traceBuffer.length > 0) {
        traceBuffer.push(item);
      } else {
        pendingOpeningThinking.push(item);
      }
      continue;
    }
    if (item.type === "tools") {
      if (pendingOpeningThinking.length > 0) {
        traceBuffer.push(...pendingOpeningThinking);
        pendingOpeningThinking = [];
      }
      traceBuffer.push(item);
      toolEntries.push(...item.entries);
      continue;
    }
    if (item.type === "commentary") {
      if (carriesSecret(item.entry.text)) {
        // Keep token-bearing commentary out of inline prose; fold into trace where it is withheld.
        if (pendingOpeningThinking.length > 0) {
          traceBuffer.push(...pendingOpeningThinking);
          pendingOpeningThinking = [];
        }
        traceBuffer.push(item);
        continue;
      }
      if (item.entry.text.trim() === "") continue;
      // Keep an opening thinking note attached to the round's tools if tools follow;
      // otherwise flush it when no tools follow yet.
      const hasLaterTools = idx < lastToolsIdx;
      if (!hasLaterTools && pendingOpeningThinking.length > 0) {
        traceBuffer.push(...pendingOpeningThinking);
        pendingOpeningThinking = [];
      }
      flushTrace();
      segments.push({ kind: "commentary", key: item.key, entry: item.entry });
    }
  }

  if (pendingOpeningThinking.length > 0) {
    traceBuffer.push(...pendingOpeningThinking);
    pendingOpeningThinking = [];
  }
  flushTrace();

  return { segments, toolEntries, shown, legacy: legacyNote, artifacts };
}

/** The newest stored stamp in a turn — its head's time when it has no answer. */
export function lastCreated(items: ThreadItem[]): string | null {
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if (item.type === "pending") continue;
    if (item.type === "tools") {
      const last = item.entries[item.entries.length - 1];
      if (last) return last.created ?? null;
      continue;
    }
    return item.entry.created ?? null;
  }
  return null;
}
