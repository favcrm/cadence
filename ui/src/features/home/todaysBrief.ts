import type { Routine, RoutineRun } from "../../lib/types";
import type { StagedWrite } from "../decisions/stagedWrite";

export const QUIET_SKIP_STATES = new Set([
  "skipped_empty",
  "skipped_quiet_hours",
  "skipped_busy",
  "skipped_stale",
  "skipped_daily_cap",
]);

const BRIEF_WINDOW_SECS = 86_400;

export interface BriefWaitingItem {
  id: string;
  title: string;
  kind: "decision" | "routine_run";
  actionId?: string;
  routineId?: string;
  subtitle?: string;
}

export interface BriefFinishedItem {
  id: string;
  name: string;
  agentAlias: string;
  lastRunAt: number;
}

export interface BriefQuietItem {
  id: string;
  name: string;
  agentAlias: string;
  state: string;
  lastRunAt: number;
}

export interface TodaysBriefSummary {
  waitingCount: number;
  waitingItems: BriefWaitingItem[];
  finishedCount: number;
  finishedItems: BriefFinishedItem[];
  quietCount: number;
  quietItems: BriefQuietItem[];
  hasActivity: boolean;
}

export function buildTodaysBrief(input: {
  pendingDecisions: readonly StagedWrite[];
  routines: readonly Routine[];
  waitingRuns: readonly RoutineRun[];
  nowSec: number;
}): TodaysBriefSummary {
  const { pendingDecisions, routines, waitingRuns, nowSec } = input;
  const waitingItems: BriefWaitingItem[] = [
    ...pendingDecisions.map((d) => ({
      id: `dec-${d.id}`,
      title: d.title,
      kind: "decision" as const,
      actionId: d.id,
      subtitle: d.origin?.actor ?? d.proposer?.label ?? d.app ?? undefined,
    })),
    ...waitingRuns.map((run) => ({
      id: `run-${run.id}`,
      title: run.routine_name ?? run.routine_id,
      kind: "routine_run" as const,
      routineId: run.routine_id,
      subtitle: run.agent_alias,
    })),
  ];

  const finishedItems: BriefFinishedItem[] = [];
  const quietItems: BriefQuietItem[] = [];

  for (const r of routines) {
    if (r.last_run_at == null || r.last_run_state == null) continue;
    if (nowSec - r.last_run_at > BRIEF_WINDOW_SECS) continue;
    if (r.last_run_state === "completed") {
      finishedItems.push({
        id: r.id,
        name: r.name,
        agentAlias: r.agent_alias,
        lastRunAt: r.last_run_at,
      });
    } else if (QUIET_SKIP_STATES.has(r.last_run_state)) {
      quietItems.push({
        id: r.id,
        name: r.name,
        agentAlias: r.agent_alias,
        state: r.last_run_state,
        lastRunAt: r.last_run_at,
      });
    }
  }

  finishedItems.sort((a, b) => b.lastRunAt - a.lastRunAt);
  quietItems.sort((a, b) => b.lastRunAt - a.lastRunAt);

  const waitingCount = waitingItems.length;
  const finishedCount = finishedItems.length;
  const quietCount = quietItems.length;

  return {
    waitingCount,
    waitingItems,
    finishedCount,
    finishedItems,
    quietCount,
    quietItems,
    hasActivity: waitingCount > 0 || finishedCount > 0 || quietCount > 0,
  };
}
