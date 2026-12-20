import { useTranslate } from "../../lib/locale";
import type { Routine, RoutineRun, StagedRoutineProposal } from "../../lib/types";
import Button from "../../ui/Button";
import { describeRunState } from "./routineRunsView";
import {
  isEventReminder,
  reminderOutcome,
  routineTitle,
  scheduleSummary,
  statusMeta,
  targetPathLabel,
  targetSummary,
} from "./routinesModel";

export interface RoutineRowProps {
  routine: Routine;
  viewerZone: string;
  onOpen: (id: string) => void;
}

export function RoutineRow({ routine: r, viewerZone, onOpen }: RoutineRowProps) {
  const t = useTranslate();
  const meta = statusMeta(r);
  const guardrailChips: string[] = [];
  if (r.active_hours) {
    guardrailChips.push(
      t("Active {start}–{end}")
        .replace("{start}", () => r.active_hours!.start)
        .replace("{end}", () => r.active_hours!.end),
    );
  }
  if (r.idle_only) {
    guardrailChips.push(t("Idle only"));
  }
  if (r.max_runs_per_day != null) {
    guardrailChips.push(t("Max {n}/day").replace("{n}", String(r.max_runs_per_day)));
  }
  if (r.max_runs != null) {
    guardrailChips.push(t("Max {n} total").replace("{n}", String(r.max_runs)));
  }
  return (
    <button
      type="button"
      className="rtn-row"
      data-record-id={r.id}
      onClick={() => onOpen(r.id)}
    >
      <span className="rtn-row-main">
        <b>{routineTitle(r, t)}</b>
        <small>
          {scheduleSummary(r, t, viewerZone)} · {targetSummary(r, t)}
        </small>
        {r.target_kind === "reminder" && (isEventReminder(r) || r.last_run_state !== null) && (
          <small>{t("Last outcome")}: {t(reminderOutcome(r.last_run_state))}</small>
        )}
        {r.target_kind !== "reminder" && r.last_run_state !== null && (
          <small className="rtn-row-outcome">
            {t("Last run")}: {t(describeRunState(r.last_run_state).label)}
          </small>
        )}
        <span className="rtn-row-path">{targetPathLabel(r)}</span>
        {guardrailChips.length > 0 && (
          <span className="rtn-guardrail-chips">
            {guardrailChips.map((chip) => (
              <span key={chip} className="rtn-guardrail-chip num">
                {chip}
              </span>
            ))}
          </span>
        )}
      </span>
      <span className="rtn-pill" data-tone={meta.tone}>
        <span className="rtn-pill-dot" aria-hidden />
        {t(meta.label)}
      </span>
    </button>
  );
}

export interface RoutineListsSectionProps {
  waitingRuns: RoutineRun[];
  proposals: StagedRoutineProposal[];
  scheduled: Routine[];
  events: Routine[];
  canMutate: boolean;
  busy: boolean;
  viewerZone: string;
  onOpenRoutine: (id: string) => void;
  onDecideRun: (runId: string, decision: "approve" | "dismiss") => void;
  onDecideProposal: (proposalId: string, decision: "approve" | "dismiss") => void;
}

export function RoutineListsSection({
  waitingRuns,
  proposals,
  scheduled,
  events,
  canMutate,
  busy,
  viewerZone,
  onOpenRoutine,
  onDecideRun,
  onDecideProposal,
}: RoutineListsSectionProps) {
  const t = useTranslate();
  return (
    <>
      {waitingRuns.length > 0 && (
        <section data-work-panel="waiting-routine-steps">
          <div className="ap-panel-h">
            <h3>{t("Waiting step approvals")}</h3>
          </div>
          <div className="ap-rows">
            {waitingRuns.map((run) => {
              const waitingStep =
                (run.checklist_state ?? run.checklist ?? []).find(
                  (s) => s.state === "waiting_approval",
                )?.label ?? t("Ask for approval first");
              return (
                <div key={run.id} className="ap-row flex-wrap gap-2">
                  <span className="min-w-0">
                    <b className="text-ink-100">{run.routine_name ?? run.routine_id}</b>{" "}
                    <span className="text-warn text-micro">({waitingStep})</span>
                  </span>
                  {canMutate ? (
                    <span className="flex flex-wrap items-center gap-1.5">
                      <Button
                        size="sm"
                        variant="primary"
                        onClick={() => onDecideRun(run.id, "approve")}
                        disabled={busy}
                      >
                        {t("Approve & send")}
                      </Button>
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => onDecideRun(run.id, "dismiss")}
                        disabled={busy}
                      >
                        {t("Dismiss")}
                      </Button>
                    </span>
                  ) : (
                    <small className="num text-warn">{t("Waiting for you")}</small>
                  )}
                </div>
              );
            })}
          </div>
        </section>
      )}

      {proposals.length > 0 && (
        <section data-work-panel="staged-routines">
          <div className="ap-panel-h">
            <h3>{t("Proposed by agents")}</h3>
          </div>
          <div className="ap-rows">
            {proposals.map((p) => (
              <div key={p.id} className="ap-row flex-wrap gap-2">
                <span className="min-w-0">
                  {p.title}{" "}
                  <span className="text-ink-500 text-micro">
                    ({p.kind === "wiki_propose" ? t("Playbook draft") : t("Routine draft")})
                  </span>
                </span>
                {canMutate ? (
                  <span className="flex flex-wrap items-center gap-1.5">
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={() => onDecideProposal(p.id, "approve")}
                      disabled={busy}
                    >
                      {t("Approve")}
                    </Button>
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => onDecideProposal(p.id, "dismiss")}
                      disabled={busy}
                    >
                      {t("Dismiss")}
                    </Button>
                  </span>
                ) : (
                  <small className="num text-warn">{t("Waiting for you")}</small>
                )}
              </div>
            ))}
          </div>
        </section>
      )}

      <section data-work-panel="scheduled-routines">
        <div className="ap-panel-h">
          <h3>{t("Scheduled")}</h3>
          <span className="text-micro text-ink-500 num">{scheduled.length}</span>
        </div>
        {scheduled.length === 0 ? (
          <p className="text-label text-ink-500">
            {t("No scheduled routines yet. Minimum interval is 15 minutes with an explicit IANA timezone.")}
          </p>
        ) : (
          <div className="ap-rows">
            {scheduled.map((r) => (
              <RoutineRow key={r.id} routine={r} viewerZone={viewerZone} onOpen={onOpenRoutine} />
            ))}
          </div>
        )}
      </section>

      <section data-work-panel="event-routines">
        <div className="ap-panel-h">
          <h3>{t("When something happens")}</h3>
          <span className="text-micro text-ink-500 num">{events.length}</span>
        </div>
        {events.length === 0 ? (
          <p className="text-label text-ink-500">
            {t("No event-triggered routines configured for this agent.")}
          </p>
        ) : (
          <div className="ap-rows">
            {events.map((r) => (
              <RoutineRow key={r.id} routine={r} viewerZone={viewerZone} onOpen={onOpenRoutine} />
            ))}
          </div>
        )}
      </section>
    </>
  );
}
