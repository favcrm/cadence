import { useEffect, useMemo, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import type { AgentsPayload, Routine, RoutineRun } from "../../lib/types";
import Link from "../../ui/Link";
import { routinesApi } from "../agents/routinesApi";
import type { StagedWrite } from "../decisions/stagedWrite";
import { routineReviewHref } from "./needs";
import { buildTodaysBrief } from "./todaysBrief";

const QUIET_SKIP_STATE_LABELS: Record<string, string> = {
  skipped_empty: "No changes",
  skipped_quiet_hours: "Quiet hours",
  skipped_busy: "Agent busy",
  skipped_stale: "Stale",
  skipped_daily_cap: "Daily cap",
};

export interface TodaysBriefCardProps {
  hosted?: boolean | null;
  canReadRoutines?: boolean;
  hostedRoster?: AgentsPayload | null;
  pendingDecisions: readonly StagedWrite[];
  onOpenDecision?: (actionId: string) => void;
  routinesHref?: string;
}

export default function TodaysBriefCard({
  hosted = null,
  canReadRoutines = true,
  hostedRoster,
  pendingDecisions,
  onOpenDecision,
  routinesHref = "/agents/master?tab=routines",
}: TodaysBriefCardProps) {
  const t = useTranslate();
  const [routines, setRoutines] = useState<Routine[]>([]);
  const [waitingRuns, setWaitingRuns] = useState<RoutineRun[]>([]);
  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000));
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (hosted !== true || !canReadRoutines || !privateReadsAllowed()) {
      setRoutines([]);
      setWaitingRuns([]);
      setLoadErr(null);
      return;
    }
    let cancelled = false;
    const generation = privateSessionGeneration();
    const stop = onPrivateReadsPaused(() => {
      cancelled = true;
      setRoutines([]);
      setWaitingRuns([]);
      setLoadErr(null);
    });
    routinesApi
      .list()
      .then((res) => {
        if (cancelled || generation !== privateSessionGeneration() || !privateReadsAllowed()) return;
        setRoutines(res.routines ?? []);
        setWaitingRuns(res.waiting_runs ?? []);
        setNowSec(Math.floor(Date.now() / 1000));
        setLoadErr(null);
      })
      .catch((e: unknown) => {
        if (cancelled || generation !== privateSessionGeneration()) return;
        setRoutines([]);
        setWaitingRuns([]);
        if (e instanceof ApiError && (e.status === 404 || e.status === 405 || e.status === 501)) {
          setLoadErr(null);
          return;
        }
        setLoadErr(e instanceof ApiError ? e.message : t("Could not load routine summary."));
      });
    return () => {
      cancelled = true;
      stop();
    };
  }, [hosted, canReadRoutines, t]);

  const brief = useMemo(
    () =>
      buildTodaysBrief({
        pendingDecisions,
        routines,
        waitingRuns,
        nowSec,
      }),
    [pendingDecisions, routines, waitingRuns, nowSec],
  );

  if (hosted !== true || dismissed || (!brief.hasActivity && loadErr === null)) return null;

  const summaryParts = [
    `${brief.waitingCount} ${t("waiting on you (@guard)")}`,
    `${brief.finishedCount} ${t("finished runs")}`,
    `${brief.quietCount} ${t("quiet checks (0 tokens)")}`,
  ].join(" · ");

  const defaultRoutinesHref = routineReviewHref(undefined, hostedRoster) ?? routinesHref;
  const hrefForAlias = (alias?: string) => routineReviewHref(alias, hostedRoster) ?? defaultRoutinesHref;

  return (
    <section
      className="card steps px-3.5"
      aria-label={t("Today's Brief")}
      data-todays-brief-card
      data-open={open || undefined}
    >
      <div className="flex items-center gap-2 min-w-0">
        <h2 className="flex items-center min-w-0 flex-1">
          <button
            type="button"
            className="steps-head"
            aria-expanded={open}
            onClick={() => setOpen((cur) => !cur)}
          >
            <span className="steps-caret num shrink-0" aria-hidden>
              ›
            </span>
            <span className="text-secondary font-semibold text-ink-100 shrink-0">
              {t("Today's Brief")}
            </span>
            <span className="text-label min-w-0 truncate flex-1 text-left text-ink-500">
              {summaryParts}
            </span>
          </button>
        </h2>
        <button
          type="button"
          className="text-label text-ink-500 hover:text-ink-200 shrink-0 self-center"
          onClick={() => setDismissed(true)}
          aria-label={t("Dismiss")}
        >
          ✕
        </button>
      </div>

      <div className="steps-body" aria-hidden={!open} inert={!open}>
        <div className="min-h-0 overflow-hidden">
          {loadErr && (
            <p className="text-micro text-fail pb-2" role="status">
              {loadErr}
            </p>
          )}
          <dl className="grid grid-cols-1 sm:grid-cols-3 gap-x-4 gap-y-2 pb-3">
            <div className="min-w-0">
              <dt className="slabel">
                {t("Waiting on you (@guard)")} <span className="num">{brief.waitingCount}</span>
              </dt>
              <dd className="text-label text-ink-300 min-w-0 space-y-1">
                {brief.waitingItems.length === 0 ? (
                  <span className="text-ink-500">{t("None")}</span>
                ) : (
                  brief.waitingItems.slice(0, 3).map((item) => {
                    const actionId = item.actionId;
                    return (
                      <div key={item.id} className="truncate">
                        {actionId && onOpenDecision ? (
                          <button
                            type="button"
                            className="lnk block max-w-full truncate text-left"
                            onClick={() => onOpenDecision(actionId)}
                          >
                            {item.title}
                          </button>
                        ) : (
                          <Link href={hrefForAlias(item.subtitle)} className="lnk block max-w-full truncate">
                            {item.title}
                          </Link>
                        )}
                      </div>
                    );
                  })
                )}
              </dd>
            </div>

            <div className="min-w-0">
              <dt className="slabel">
                {t("Finished runs")} <span className="num">{brief.finishedCount}</span>
              </dt>
              <dd className="text-label text-ink-300 min-w-0 space-y-1">
                {brief.finishedItems.length === 0 ? (
                  <span className="text-ink-500">{t("None")}</span>
                ) : (
                  brief.finishedItems.slice(0, 3).map((item) => (
                    <div key={item.id} className="truncate">
                      <Link href={hrefForAlias(item.agentAlias)} className="lnk block max-w-full truncate">
                        {item.name} ({item.agentAlias})
                      </Link>
                    </div>
                  ))
                )}
              </dd>
            </div>

            <div className="min-w-0">
              <dt className="slabel">
                {t("Quiet checks · 0 LLM tokens")} <span className="num">{brief.quietCount}</span>
              </dt>
              <dd className="text-label text-ink-300 min-w-0 space-y-1">
                {brief.quietItems.length === 0 ? (
                  <span className="text-ink-500">{t("None")}</span>
                ) : (
                  brief.quietItems.slice(0, 3).map((item) => (
                    <div key={item.id} className="truncate text-ink-400">
                      {item.name} · {t(QUIET_SKIP_STATE_LABELS[item.state] ?? item.state)}
                    </div>
                  ))
                )}
              </dd>
            </div>
          </dl>
          <div className="pb-2.5 text-micro">
            <Link href={defaultRoutinesHref} className="lnk">
              {t("Open routines")}
            </Link>
          </div>
        </div>
      </div>
    </section>
  );
}
