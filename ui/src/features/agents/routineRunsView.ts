import type { Routine, RoutineRun } from "../../lib/types";

export type HeartbeatNotifyMode = "changes_only" | "escalations_only" | "always";
export type RunFilter = "all" | "raised" | "held" | "errors";
export type RunBucket = "raised" | "held" | "error";

export interface RunDisplay {
  bucket: RunBucket;
  label: string;
  tone: "ok" | "warn" | "fail" | "ink";
  detail: string | null;
  reasonKey: string | null;
  reasonLabel: string | null;
  zeroTokens: boolean;
}

export interface RunReasonSummary {
  key: string;
  label: string;
  count: number;
}

export interface RoutineRunsSummary {
  total: number;
  raised: number;
  held: number;
  errors: number;
  zeroTokenCount: number;
  reasons: RunReasonSummary[];
}

export function describeRunState(state: string, skipReason?: string | null): RunDisplay {
  switch (state) {
    case "completed":
      return {
        bucket: "raised",
        label: "Raised",
        tone: "ok",
        detail: null,
        reasonKey: null,
        reasonLabel: null,
        zeroTokens: false,
      };
    case "waiting_approval":
      return {
        bucket: "raised",
        label: "Needs approval",
        tone: "warn",
        detail: null,
        reasonKey: null,
        reasonLabel: null,
        zeroTokens: false,
      };
    case "running":
      return {
        bucket: "raised",
        label: "Running",
        tone: "ok",
        detail: null,
        reasonKey: null,
        reasonLabel: null,
        zeroTokens: false,
      };
    case "failed":
      return {
        bucket: "error",
        label: "Failed",
        tone: "fail",
        detail: null,
        reasonKey: null,
        reasonLabel: null,
        zeroTokens: false,
      };
    case "skipped_empty":
      if (skipReason === "no_changes") {
        return {
          bucket: "held",
          label: "Held back · no changes",
          tone: "ink",
          detail: "Skipped (no changes) — 0 LLM tokens used",
          reasonKey: "no_changes",
          reasonLabel: "no changes",
          zeroTokens: true,
        };
      }
      return {
        bucket: "held",
        label: "Held back · 0 items",
        tone: "ink",
        detail: "Script found 0 items — 0 LLM tokens used",
        reasonKey: "empty",
        reasonLabel: "0 items",
        zeroTokens: true,
      };
    case "skipped_quiet_hours":
      return {
        bucket: "held",
        label: "Held back · quiet hours",
        tone: "ink",
        detail: "Skipped (quiet hours) — 0 LLM tokens used",
        reasonKey: "quiet_hours",
        reasonLabel: "quiet hours",
        zeroTokens: true,
      };
    case "skipped_busy":
      return {
        bucket: "held",
        label: "Held back · agent busy",
        tone: "ink",
        detail: "Skipped (agent busy) — 0 LLM tokens used",
        reasonKey: "busy",
        reasonLabel: "agent busy",
        zeroTokens: true,
      };
    case "skipped_daily_cap":
      return {
        bucket: "held",
        label: "Held back · daily cap",
        tone: "ink",
        detail: "Skipped (daily cap) — 0 LLM tokens used",
        reasonKey: "daily_cap",
        reasonLabel: "daily cap",
        zeroTokens: true,
      };
    case "skipped_stale":
      return {
        bucket: "held",
        label: "Held back · stale slot",
        tone: "ink",
        detail: "Skipped (stale slot) — 0 LLM tokens used",
        reasonKey: "stale",
        reasonLabel: "stale slot",
        zeroTokens: true,
      };
    case "skipped_overlap":
      return {
        bucket: "held",
        label: "Held back · overlap",
        tone: "ink",
        detail: "Skipped (previous run still active) — 0 LLM tokens used",
        reasonKey: "overlap",
        reasonLabel: "overlap",
        zeroTokens: true,
      };
    default:
      if (state.startsWith("skipped_")) {
        return {
          bucket: "held",
          label: "Held back",
          tone: "ink",
          detail: "0 LLM tokens used",
          reasonKey: state,
          reasonLabel: state.slice("skipped_".length).replaceAll("_", " "),
          zeroTokens: true,
        };
      }
      return {
        bucket: "raised",
        label: state,
        tone: "ink",
        detail: null,
        reasonKey: null,
        reasonLabel: null,
        zeroTokens: false,
      };
  }
}

export function describeRoutineRun(run: Pick<RoutineRun, "state" | "skip_reason">): RunDisplay {
  return describeRunState(run.state, run.skip_reason);
}

export function summarizeRoutineRuns(runs: readonly RoutineRun[]): RoutineRunsSummary {
  let raised = 0;
  let held = 0;
  let errors = 0;
  let zeroTokenCount = 0;
  const reasonMap = new Map<string, RunReasonSummary>();

  for (const run of runs) {
    const disp = describeRoutineRun(run);
    if (disp.bucket === "raised") raised += 1;
    else if (disp.bucket === "held") held += 1;
    else errors += 1;
    if (disp.zeroTokens) zeroTokenCount += 1;
    if (disp.reasonKey && disp.reasonLabel) {
      const prev = reasonMap.get(disp.reasonKey);
      if (prev) prev.count += 1;
      else reasonMap.set(disp.reasonKey, { key: disp.reasonKey, label: disp.reasonLabel, count: 1 });
    }
  }

  const reasons = Array.from(reasonMap.values()).sort((a, b) => b.count - a.count);
  return { total: runs.length, raised, held, errors, zeroTokenCount, reasons };
}

export function filterRoutineRuns(runs: readonly RoutineRun[], filter: RunFilter): RoutineRun[] {
  if (filter === "all") return [...runs];
  return runs.filter((run) => {
    const { bucket } = describeRoutineRun(run);
    if (filter === "raised") return bucket === "raised";
    if (filter === "held") return bucket === "held";
    return bucket === "error";
  });
}

export function isHeartbeatNotifyRoutine(
  r: Pick<Routine, "trigger_kind" | "interval_mins" | "inputs">,
): boolean {
  return (
    r.trigger_kind === "schedule" &&
    (r.interval_mins != null ||
      r.inputs?.preset === "heartbeat" ||
      typeof r.inputs?.notify_mode === "string")
  );
}

export function readNotifyMode(r: Pick<Routine, "inputs">): HeartbeatNotifyMode {
  const mode = r.inputs?.notify_mode;
  if (mode === "escalations_only" || mode === "always" || mode === "changes_only") return mode;
  return "changes_only";
}

export function notifyModeLabel(mode: HeartbeatNotifyMode): string {
  switch (mode) {
    case "escalations_only":
      return "Only @guard escalations";
    case "always":
      return "Always notify";
    default:
      return "Only when changed (0-token skip)";
  }
}
