import { useEffect, useState } from "react";
import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { fmtInZone } from "../../lib/timeZone";
import type { RoutineRun } from "../../lib/types";
import Button from "../../ui/Button";
import {
  describeRoutineRun,
  filterRoutineRuns,
  summarizeRoutineRuns,
  type RunFilter,
} from "./routineRunsView";

export interface RoutineRunsPanelProps {
  routineId: string;
  runs: RoutineRun[];
  viewerZone: string;
  writable: boolean;
  busy: boolean;
  onDecideRun: (runId: string, decision: "approve" | "dismiss") => void;
}

export function RoutineRunsPanel({
  routineId,
  runs,
  viewerZone,
  writable,
  busy,
  onDecideRun,
}: RoutineRunsPanelProps) {
  const t = useTranslate();
  const [runFilter, setRunFilter] = useState<RunFilter>("all");

  useEffect(() => {
    setRunFilter("all");
  }, [routineId]);

  if (runs.length === 0) {
    return (
      <div className="rtn-drawer-form">
        <p className="text-label text-ink-500">{t("No runs recorded yet.")}</p>
      </div>
    );
  }

  const summary = summarizeRoutineRuns(runs);
  const visibleRuns = filterRoutineRuns(runs, runFilter);
  const pct = (n: number) => `${Math.round((n / Math.max(1, summary.total)) * 100)}%`;

  return (
    <div className="rtn-drawer-form">
      <section className="rtn-digest-card" data-digest-breakdown aria-label={t("Digest breakdown")}>
        <div className="rtn-digest-top">
          <span className="rtn-digest-headline num">
            {t("{total} runs · {raised} raised · {held} held back")
              .replace("{total}", String(summary.total))
              .replace("{raised}", String(summary.raised))
              .replace("{held}", String(summary.held))}
            {summary.errors > 0
              ? ` · ${summary.errors} ${t("failed")}`
              : ""}
          </span>
          {summary.zeroTokenCount > 0 && (
            <span className="rtn-digest-savings num">
              {t("{n} skipped · 0 LLM tokens").replace("{n}", String(summary.zeroTokenCount))}
            </span>
          )}
        </div>
        <div className="rtn-digest-bar" aria-hidden="true">
          {summary.raised > 0 && (
            <div className="rtn-digest-bar-seg raised" style={{ width: pct(summary.raised) }} />
          )}
          {summary.held > 0 && (
            <div className="rtn-digest-bar-seg held" style={{ width: pct(summary.held) }} />
          )}
          {summary.errors > 0 && (
            <div className="rtn-digest-bar-seg err" style={{ width: pct(summary.errors) }} />
          )}
        </div>
        {summary.reasons.length > 0 && (
          <div className="rtn-digest-reasons">
            {summary.reasons.map((item) => (
              <span key={item.key} className="rtn-digest-reason-chip num">
                {item.count} {t(item.label)}
              </span>
            ))}
          </div>
        )}
      </section>

      <div className="rtn-run-filters" data-run-filters role="group" aria-label={t("Filter recent runs")}>
        <button
          type="button"
          className="rtn-filter-chip num"
          data-run-filter="all"
          aria-pressed={runFilter === "all"}
          onClick={() => setRunFilter("all")}
        >
          {t("All")} {summary.total}
        </button>
        <button
          type="button"
          className="rtn-filter-chip num"
          data-run-filter="raised"
          aria-pressed={runFilter === "raised"}
          onClick={() => setRunFilter("raised")}
        >
          {t("Raised")} {summary.raised}
        </button>
        <button
          type="button"
          className="rtn-filter-chip num"
          data-run-filter="held"
          aria-pressed={runFilter === "held"}
          onClick={() => setRunFilter("held")}
        >
          {t("Held back")} {summary.held}
        </button>
        {summary.errors > 0 && (
          <button
            type="button"
            className="rtn-filter-chip num"
            data-run-filter="errors"
            aria-pressed={runFilter === "errors"}
            onClick={() => setRunFilter("errors")}
          >
            {t("Errors")} {summary.errors}
          </button>
        )}
      </div>

      {visibleRuns.length === 0 ? (
        <p className="text-label text-ink-500">{t("No runs match this filter.")}</p>
      ) : (
        <div className="ap-rows">
          {visibleRuns.map((run) => {
            const disp = describeRoutineRun(run);
            return (
              <div key={run.id} className="ap-row rtn-run-row" data-run-id={run.id}>
                <span className="rtn-run-main min-w-0">
                  <span className="rtn-run-head">
                    <span className="rtn-pill" data-tone={disp.tone}>
                      <span className="rtn-pill-dot" aria-hidden />
                      {t(disp.label)}
                    </span>
                    <span className="text-ink-500 text-micro">({run.trigger_source})</span>
                  </span>
                  {disp.detail && (
                    <span className="block text-micro text-ink-500">{t(disp.detail)}</span>
                  )}
                  {run.error && (
                    <span className="block text-micro text-fail break-words">{run.error}</span>
                  )}
                </span>
                <span className="rtn-run-side">
                  {writable && run.state === "waiting_approval" && (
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
                  )}
                  <small className="num">
                    {fmtInZone(run.started_at, viewerZone) ?? fmtTime(run.started_at)}
                  </small>
                </span>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
