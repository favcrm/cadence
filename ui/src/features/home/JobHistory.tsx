import { useEffect, useMemo, useRef, useState } from "react";
import { activityTimeMs } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import type { ActivityStateFilter } from "../../lib/router";
import type { AgentFeedItem } from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import { IconRefresh, IconSearch } from "../../ui/icons";
import { isolate } from "../decisions/stagedWrite";
import AgentUpdates from "./AgentUpdates";
import {
  feedStepProgress,
  feedToneForState,
  formatFeedAge,
  formatFeedClock,
  jobLifecycleState,
  liveElapsedSeconds,
  type DispatchedJobState,
} from "./feedRailModel";
import RailFeedDrawer from "./RailFeedDrawer";

export type HistoryStateFilter = "all" | ActivityStateFilter;
export type HistoryScopeFilter = "all" | "tickets" | "direct";

const HISTORY_STATE_RANK: Record<DispatchedJobState, number> = {
  stalled: 0,
  in_progress: 1,
  finished: 2,
};

function sortHistoryJobs(items: readonly AgentFeedItem[]): AgentFeedItem[] {
  return [...items].sort((a, b) => {
    const rankDiff = HISTORY_STATE_RANK[jobLifecycleState(a)] - HISTORY_STATE_RANK[jobLifecycleState(b)];
    if (rankDiff !== 0) return rankDiff;
    return (Date.parse(b.updated_at) || 0) - (Date.parse(a.updated_at) || 0);
  });
}

function stepSegmentClass(status: "done" | "active" | "wait" | "fail"): string {
  if (status === "done") return "is-ok";
  if (status === "active") return "is-live";
  if (status === "fail") return "is-fail";
  return "";
}

/** Full-page dispatched job history and live/stalled job inspector (`/activity`). */
export default function JobHistory({
  stateFilter,
  onStateFilter,
  readOnly,
  homeHref,
  onOpenIssue,
  onAskFeedItem,
}: {
  stateFilter: HistoryStateFilter;
  onStateFilter: (next: HistoryStateFilter) => void;
  readOnly: boolean;
  homeHref: string;
  onOpenIssue?: (id: string) => void;
  onAskFeedItem?: (item: AgentFeedItem) => void;
}) {
  const t = useTranslate();
  const [scope, setScope] = useState<HistoryScopeFilter>("all");
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const triggerRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches ?? false;
    if (reduced) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  const refresh = () => {
    setRefreshing(true);
    void resources.agents.revalidate().finally(() => setRefreshing(false));
  };

  return (
    <section className="jh-page px-4 lg:px-8 py-5" aria-labelledby="job-history-title">
      <div className="jh-head">
        <div className="jh-head-left">
          <Link href={homeHref} className="jh-back">
            ← {t("Home")}
          </Link>
          <div>
            <h1 id="job-history-title" className="text-section font-medium text-ink-100">
              {t("Job History")}
            </h1>
            <p className="text-label text-ink-400 mt-0.5">
              {t("All dispatched jobs across tickets and direct sessions.")}
            </p>
          </div>
        </div>
        <Button variant="ghost" size="sm" icon={<IconRefresh />} disabled={refreshing} onClick={refresh}>
          {refreshing ? t("Refreshing…") : t("Refresh")}
        </Button>
      </div>

      <AgentUpdates maxItems={200}>
        {({ items, loading, notices }) => (
          <JobHistoryBody
            items={items}
            loading={loading}
            notices={notices}
            stateFilter={stateFilter}
            onStateFilter={onStateFilter}
            scope={scope}
            onScope={setScope}
            query={query}
            onQuery={setQuery}
            nowMs={nowMs}
            selectedId={selectedId}
            readOnly={readOnly}
            onSelect={(id, el) => {
              triggerRef.current = el;
              setSelectedId(id);
            }}
            onCloseDrawer={(restoreFocus = true) => {
              setSelectedId(null);
              if (restoreFocus) triggerRef.current?.focus();
            }}
            onOpenIssue={onOpenIssue}
            onAskFeedItem={onAskFeedItem}
          />
        )}
      </AgentUpdates>
    </section>
  );
}

function JobHistoryBody({
  items,
  loading,
  notices,
  stateFilter,
  onStateFilter,
  scope,
  onScope,
  query,
  onQuery,
  nowMs,
  selectedId,
  readOnly,
  onSelect,
  onCloseDrawer,
  onOpenIssue,
  onAskFeedItem,
}: {
  items: readonly AgentFeedItem[];
  loading: boolean;
  notices: React.ReactNode;
  stateFilter: HistoryStateFilter;
  onStateFilter: (next: HistoryStateFilter) => void;
  scope: HistoryScopeFilter;
  onScope: (next: HistoryScopeFilter) => void;
  query: string;
  onQuery: (next: string) => void;
  nowMs: number;
  selectedId: string | null;
  readOnly: boolean;
  onSelect: (id: string, trigger: HTMLButtonElement) => void;
  onCloseDrawer: (restoreFocus?: boolean) => void;
  onOpenIssue?: (id: string) => void;
  onAskFeedItem?: (item: AgentFeedItem) => void;
}) {
  const t = useTranslate();

  const counts = useMemo(() => {
    let inProgress = 0;
    let stalled = 0;
    let finished = 0;
    for (const item of items) {
      const lifecycle = jobLifecycleState(item);
      if (lifecycle === "in_progress") inProgress += 1;
      else if (lifecycle === "stalled") stalled += 1;
      else finished += 1;
    }
    return { all: items.length, in_progress: inProgress, stalled, finished };
  }, [items]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return sortHistoryJobs(items).filter((item) => {
      if (stateFilter !== "all" && jobLifecycleState(item) !== stateFilter) return false;
      if (scope === "tickets" && !item.ticket_id) return false;
      if (scope === "direct" && item.ticket_id) return false;
      if (q) {
        const hay = [
          item.task_title,
          item.latest_action,
          item.alias,
          item.role,
          item.ticket_id ?? "",
          item.state_label,
          item.pr_ref ?? "",
        ]
          .join(" ")
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [items, stateFilter, scope, query]);

  const selectedItem = useMemo(
    () => (selectedId ? items.find((item) => item.id === selectedId) ?? null : null),
    [items, selectedId],
  );

  const statButtons: { key: HistoryStateFilter; label: string; dot: string; count: number }[] = [
    { key: "all", label: t("All jobs"), dot: "info", count: counts.all },
    { key: "in_progress", label: t("In progress"), dot: "live", count: counts.in_progress },
    { key: "stalled", label: t("Stalled"), dot: "live-warn", count: counts.stalled },
    { key: "finished", label: t("Finished"), dot: "muted", count: counts.finished },
  ];

  return (
    <>
      <div className="jh-stats" role="group" aria-label={t("Filter jobs by lifecycle state")}>
        {statButtons.map((card) => (
          <button
            key={card.key}
            type="button"
            className="jh-stat-pill"
            data-history-filter={card.key}
            aria-pressed={stateFilter === card.key}
            onClick={() => onStateFilter(card.key)}
          >
            <span className="jh-stat-label">
              <span className={`sdot ${card.dot}`} aria-hidden="true" />
              {card.label}
            </span>
            <span className="jh-stat-val num">{card.count}</span>
          </button>
        ))}
      </div>

      <div className="jh-toolbar">
        <div className="jh-search-wrap">
          <span className="jh-search-icon" aria-hidden="true">
            <IconSearch />
          </span>
          <input
            type="search"
            className="jh-search"
            value={query}
            onChange={(event) => onQuery(event.currentTarget.value)}
            placeholder={t("Search ticket ID, agent, or summary…")}
            aria-label={t("Search dispatched jobs")}
          />
        </div>
        <div className="jh-seg" role="group" aria-label={t("Filter job scope")}>
          {(
            [
              { key: "all", label: t("All") },
              { key: "tickets", label: t("Tickets") },
              { key: "direct", label: t("Direct jobs") },
            ] as const
          ).map((opt) => (
            <button
              key={opt.key}
              type="button"
              data-history-scope={opt.key}
              aria-pressed={scope === opt.key}
              onClick={() => onScope(opt.key)}
            >
              {opt.label}
            </button>
          ))}
        </div>
      </div>

      {notices}

      {loading && items.length === 0 ? (
        <p className="jh-empty">{t("Loading dispatched jobs…")}</p>
      ) : filtered.length === 0 ? (
        <p className="jh-empty">{t("No dispatched jobs match these filters.")}</p>
      ) : (
        <div className="jh-list">
          {filtered.map((item) => {
            const lifecycle = jobLifecycleState(item);
            const tone = feedToneForState(item.state);
            const badgeTone =
              lifecycle === "in_progress" ? "ok" : lifecycle === "stalled" ? "warn" : "muted";
            const badgeText =
              lifecycle === "in_progress"
                ? t("In progress")
                : lifecycle === "stalled"
                  ? t("Stalled")
                  : t("Finished");
            const dotClass =
              lifecycle === "in_progress"
                ? "sdot live"
                : lifecycle === "stalled"
                  ? "sdot live-warn"
                  : `sdot ${tone}`;
            const elapsed =
              lifecycle === "in_progress" ? liveElapsedSeconds(item, nowMs) : null;
            const atMs = activityTimeMs(item.updated_at);
            const ageText =
              elapsed !== null
                ? formatFeedClock(elapsed)
                : atMs > 0
                  ? formatFeedAge(Math.max(0, (nowMs - atMs) / 1000))
                  : "";
            const progress = feedStepProgress(item.steps);

            return (
              <button
                key={item.id}
                type="button"
                className={`jh-row${lifecycle === "stalled" ? " is-stalled" : lifecycle === "in_progress" ? " is-live" : ""}`}
                data-history-row={item.id}
                onClick={(event) => onSelect(item.id, event.currentTarget)}
              >
                <div className="jh-row-top">
                  <div className="jh-row-badges">
                    <span className={`jh-badge ${badgeTone}`}>
                      <span className={dotClass} aria-hidden="true" />
                      {badgeText}
                    </span>
                    {lifecycle === "finished" && item.state_label ? (
                      <span className={`jh-outcome ${tone}`}>{t(item.state_label)}</span>
                    ) : null}
                    {item.ticket_id ? (
                      <span className="jh-chip">{item.ticket_id}</span>
                    ) : (
                      <span className="jh-chip direct">{t("Direct job")}</span>
                    )}
                  </div>
                  {ageText ? <span className="jh-row-time num">{ageText}</span> : null}
                </div>
                <div className="jh-row-title">
                  <bdi>{isolate(item.latest_action || item.task_title)}</bdi>
                </div>
                <div className="jh-row-foot">
                  <div className="jh-row-meta">
                    <strong>
                      <bdi>{isolate(item.alias)}</bdi>
                    </strong>
                    <span>· {item.role}</span>
                    {item.pr_ref ? <span>· {item.pr_ref}</span> : null}
                  </div>
                  {item.steps && item.steps.length > 0 ? (
                    <div className="jh-row-phase">
                      <div className="rc-phase-bar" aria-hidden="true">
                        {item.steps.map((step, idx) => (
                          <span
                            key={`${step.label}:${idx}`}
                            className={`rc-phase-seg ${stepSegmentClass(step.status)}`}
                          />
                        ))}
                      </div>
                      {progress ? (
                        <span className="rc-meta num">
                          {progress.current}/{progress.total}
                        </span>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              </button>
            );
          })}
        </div>
      )}

      <RailFeedDrawer
        target={selectedItem ? { kind: "feed_item", item: selectedItem } : null}
        readOnly={readOnly}
        onOpenIssue={onOpenIssue}
        onAskFeedItem={onAskFeedItem}
        onCheckDecision={async () => {}}
        onReviewDecision={() => {}}
        onClose={onCloseDrawer}
      />
    </>
  );
}
