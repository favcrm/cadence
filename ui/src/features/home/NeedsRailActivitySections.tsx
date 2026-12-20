import { useCallback, useId, type ReactNode, type Ref } from "react";
import { useTranslate } from "../../lib/locale";
import type { AgentFeedItem, ManagedDeliveryTarget } from "../../lib/types";
import Link from "../../ui/Link";
import { mcpActivitySubject, mcpActivityTitle } from "../decisions/mcpActivity";
import { ageText, isolate, titleOf, type StagedWrite } from "../decisions/stagedWrite";
import { LiveJobCard } from "./LiveJobCard";
import { RailCard } from "./RailCard";
import {
  FEED_CATEGORY_ORDER,
  stagedApprovalGroupKey,
  type FeedCategory,
  type UnifiedTodoItem,
} from "./railModel";
import { deliveryTargetKey, type ManagedDeliveryActivity } from "./useManagedDeliveryActivity";

const APPROVAL_PREVIEW = 3;
const ATTENTION_PREVIEW = 5;
const LIVE_PREVIEW = 3;

export type ActivityFilter = FeedCategory | "tickets" | "workspace";

type DeliveryCard = ManagedDeliveryActivity["cards"][number];

export interface NeedsRailActivitySectionsProps {
  /** Pending approval section state and items. */
  showApprovals: boolean;
  approvals: readonly (UnifiedTodoItem | DeliveryCard)[];
  stagedById: ReadonlyMap<string, StagedWrite>;
  expanded: boolean;
  highlightPin: boolean;
  onToggleApprovals: () => void;
  renderApprovalItem: (item: UnifiedTodoItem | DeliveryCard) => ReactNode;
  onReviewStaged: (
    queue: string[],
    at: number,
    opener: Element | null,
    initialView?: "single" | "overview",
  ) => void;

  /** Shared notices rendered between Pending approval and Needs attention. */
  notices: ReactNode;

  /** Needs attention section items and state. */
  filteredAttention: readonly (UnifiedTodoItem | DeliveryCard)[];
  filteredLegacy: readonly StagedWrite[];
  filteredNeedsAttention: readonly ReactNode[];
  attentionExpanded: boolean;
  onToggleAttention: () => void;
  renderUnifiedTodoItem: (item: UnifiedTodoItem | DeliveryCard) => ReactNode;

  /** Delivery status section state and callbacks. */
  deliverySlowCount: number;
  deliveryFailures: ManagedDeliveryActivity["failures"];
  onRetryDelivery: (target: ManagedDeliveryTarget, opener: HTMLButtonElement) => void;

  /** Empty-state guards shared across sections. */
  pendingCount: number;
  hasAnyAttention: boolean;
  agentKnown: boolean;
  actionSourcesKnown: boolean;

  /** In progress section items and callbacks. */
  liveFeedItems: readonly AgentFeedItem[];
  liveExpanded: boolean;
  onToggleLive: () => void;
  inlineOpenId: string | null;
  onToggleInline: (id: string) => void;
  readOnly: boolean;
  onOpenFeedItem: (item: AgentFeedItem, opener: HTMLButtonElement) => void;
  onSteerFeedItem?: (item: AgentFeedItem, note: string) => void;
  onCheckLiveStatus: () => void;
  onOpenIssue?: (id: string) => void;
  onAskFeedItem?: (item: AgentFeedItem) => void;
  onCloseDrawer: () => void;

  /** Recent activity section items, filter, and footer slots. */
  recentHeadingRef: Ref<HTMLHeadingElement>;
  feedFilter: ActivityFilter;
  onFeedFilterChange: (next: ActivityFilter) => void;
  agentNotices: ReactNode;
  recentRows: readonly ReactNode[];
  settled: readonly UnifiedTodoItem[];
  loading: boolean;
  decidedCount: number;
  permissionHistory: ReactNode;
  hasFeedItems: boolean;
}

/**
 * The five Home Activity rail sections: Pending approval, Needs attention,
 * Delivery status, In progress, and Recent activity.
 */
export function NeedsRailActivitySections({
  showApprovals,
  approvals,
  stagedById,
  expanded,
  highlightPin,
  onToggleApprovals,
  renderApprovalItem,
  onReviewStaged,
  notices,
  filteredAttention,
  filteredLegacy,
  filteredNeedsAttention,
  attentionExpanded,
  onToggleAttention,
  renderUnifiedTodoItem,
  deliverySlowCount,
  deliveryFailures,
  onRetryDelivery,
  pendingCount,
  hasAnyAttention,
  agentKnown,
  actionSourcesKnown,
  liveFeedItems,
  liveExpanded,
  onToggleLive,
  inlineOpenId,
  onToggleInline,
  readOnly,
  onOpenFeedItem,
  onSteerFeedItem,
  onCheckLiveStatus,
  onOpenIssue,
  onAskFeedItem,
  onCloseDrawer,
  recentHeadingRef,
  feedFilter,
  onFeedFilterChange,
  agentNotices,
  recentRows,
  settled,
  loading,
  decidedCount,
  permissionHistory,
  hasFeedItems,
}: NeedsRailActivitySectionsProps) {
  const t = useTranslate();
  const approvalListId = useId();
  const attentionListId = useId();
  const measureApprovalPin = useCallback((pin: HTMLElement | null) => {
    const viewport = pin?.closest<HTMLElement>(".activity-scroll");
    if (!pin || !viewport || typeof ResizeObserver === "undefined") return;
    const header = pin.firstElementChild;
    const measure = () => {
      // When only the heading is sticky, the section uses display: contents.
      const height = pin.getBoundingClientRect().height || header?.getBoundingClientRect().height || 0;
      viewport.style.setProperty("--activity-pinned-height", `${Math.ceil(height)}px`);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(pin);
    if (header) observer.observe(header);
    measure();
    return () => {
      observer.disconnect();
      viewport.style.removeProperty("--activity-pinned-height");
    };
  }, []);

  const visibleApprovals = expanded ? approvals : approvals.slice(0, APPROVAL_PREVIEW);
  const visibleStagedWrites = visibleApprovals.flatMap((item) => {
    if (item.kind !== "need" || item.need.action.type !== "staged") return [];
    const write = stagedById.get(item.need.action.id);
    return write ? [{ item, write }] : [];
  });
  const renderApprovalsBody = () => {
    if (visibleStagedWrites.length < 2) {
      return visibleApprovals.map(renderApprovalItem);
    }
    const groups = new Map<string, { item: UnifiedTodoItem | DeliveryCard; write: StagedWrite }[]>();
    for (const entry of visibleStagedWrites) {
      const key = stagedApprovalGroupKey(entry.write);
      const list = groups.get(key) ?? [];
      list.push(entry);
      groups.set(key, list);
    }
    const nonStagedVisible = visibleApprovals.filter(
      (item) => !(item.kind === "need" && item.need.action.type === "staged" && stagedById.has(item.need.action.id)),
    );
    return (
      <>
        {Array.from(groups.entries()).map(([groupName, entries]) => {
          const groupIds = entries
            .filter(({ write }) => write.customMcp?.activity?.priceReview === undefined)
            .map(({ write }) => write.id);
          return (
            <li key={`grp:${groupName}`} className="activity-app-group" data-approval-group={groupName}>
              <div className="activity-app-group-head">
                <span className="activity-app-group-title">
                  <bdi>{isolate(groupName)}</bdi>{" "}
                  <span className="todo-count">{entries.length}</span>
                </span>
                {groupIds.length > 1 && (
                  <button
                    type="button"
                    className="activity-expand"
                    data-review-group={groupName}
                    onClick={(event) => onReviewStaged(groupIds, 0, event.currentTarget, "overview")}
                  >
                    {t("Review group")} ({groupIds.length})
                  </button>
                )}
              </div>
              <ul className="rail-cards todo-list">
                {entries.map((e) => renderApprovalItem(e.item))}
              </ul>
            </li>
          );
        })}
        {nonStagedVisible.map(renderApprovalItem)}
      </>
    );
  };

  const hasAttention =
    filteredAttention.length > 0 ||
    filteredLegacy.length > 0 ||
    filteredNeedsAttention.length > 0;
  const stalledCount = liveFeedItems.filter((item) => item.state === "unverifiable").length;
  const visibleLive = liveExpanded ? liveFeedItems : liveFeedItems.slice(0, LIVE_PREVIEW);

  return (
    <>
      {showApprovals && (
        <section
          ref={measureApprovalPin}
          className={`activity-pin${expanded ? " is-expanded" : ""}${highlightPin ? " is-highlighted" : ""}`}
          aria-label={t("Pending approval")}
        >
          <div className="activity-approval-head activity-section-head">
            <h3>{t("Pending approval")} <span className="todo-count on">{approvals.length}</span></h3>
            {approvals.length > APPROVAL_PREVIEW && (
              <button
                type="button"
                className="activity-expand"
                aria-expanded={expanded}
                aria-controls={approvalListId}
                onClick={onToggleApprovals}
              >
                {expanded ? t("Show fewer") : t("Show {count} more").replace("{count}", String(approvals.length - APPROVAL_PREVIEW))}
              </button>
            )}
          </div>
          <ul className="rail-cards todo-list activity-approval-preview" id={approvalListId}>
            {renderApprovalsBody()}
          </ul>
        </section>
      )}
      {notices}
      {hasAttention && (() => {
        const attentionRows: ReactNode[] = [
          ...filteredAttention.map(renderUnifiedTodoItem),
          ...filteredLegacy.map((write) => {
            const activity = write.customMcp?.activity;
            const source = write.customMcp?.connectionName ?? write.app;
            const subject = mcpActivitySubject(activity, t);
            return (
              <li key={`legacy:${write.id}`} className="needrow">
                <RailCard
                  tone="warn"
                  statusLabel={t("Outcome unconfirmed")}
                  source={source ? <bdi>{isolate(source)}</bdi> : t("Workspace")}
                  title={<bdi>{isolate(activity ? mcpActivityTitle(activity, t) : titleOf(write, t))}</bdi>}
                  subject={subject ? <bdi>{isolate(subject)}</bdi> : undefined}
                  age={ageText(write.createdAt, t)}
                  meta={activity?.impact ? t(activity.impact) : t("External")}
                  external
                  onOpen={(event) => onReviewStaged([write.id], 0, event.currentTarget)}
                />
              </li>
            );
          }),
          ...filteredNeedsAttention,
        ];
        const visibleAttention = attentionExpanded ? attentionRows : attentionRows.slice(0, ATTENTION_PREVIEW);
        return (
          <section className="activity-section" aria-label={t("Needs attention")}>
            <div className="activity-section-head">
              <h3>{t("Needs attention")} <span className="todo-count">{attentionRows.length}</span></h3>
              {attentionRows.length > ATTENTION_PREVIEW && (
                <button
                  type="button"
                  className="activity-expand"
                  data-attention-expand
                  aria-expanded={attentionExpanded}
                  aria-controls={attentionListId}
                  onClick={onToggleAttention}
                >
                  {attentionExpanded
                    ? t("Show fewer")
                    : t("Show {count} more").replace("{count}", String(attentionRows.length - ATTENTION_PREVIEW))}
                </button>
              )}
            </div>
            <ul className="rail-cards todo-list" id={attentionListId}>
              {visibleAttention}
            </ul>
          </section>
        );
      })()}
      {(deliverySlowCount > 0 || deliveryFailures.length > 0) && (
        <section className="activity-section" aria-label={t("Delivery status")}>
          <div className="activity-section-head"><h3>{t("Delivery status")}</h3></div>
          {deliverySlowCount > 0 && (
            <p className="activity-delivery-loading" role="status">
              {deliverySlowCount === 1
                ? t("Loading PR status…")
                : t("Loading PR status for {count} pull requests…").replace("{count}", String(deliverySlowCount))}
            </p>
          )}
          {deliveryFailures.length > 0 && (
            <ul className="rail-cards">
              {deliveryFailures.map(({ target, retrying }) => (
                <li key={deliveryTargetKey(target)} className="needrow">
                  <RailCard
                    className="activity-delivery-failure"
                    tone="warn"
                    statusLabel={t("Delivery status unavailable")}
                    source={target.issue}
                    meta={`PR #${target.pr}`}
                    title={<bdi>{isolate(target.title)}</bdi>}
                    disabled={!onOpenIssue}
                    onOpen={() => onOpenIssue?.(target.issue)}
                    details={
                      <button
                        type="button"
                        className="activity-delivery-retry lnk"
                        aria-label={retrying ? t("Retrying…") : t("Retry delivery status for {issue}").replace("{issue}", target.issue)}
                        aria-disabled={retrying}
                        onClick={(event) => {
                          if (retrying) return;
                          onRetryDelivery(target, event.currentTarget);
                        }}
                      >
                        {t(retrying ? "Retrying…" : "Retry")}
                      </button>
                    }
                  />
                </li>
              ))}
            </ul>
          )}
        </section>
      )}
      {pendingCount === 0 && !hasAnyAttention && liveFeedItems.length === 0 && agentKnown && actionSourcesKnown && (
        <p className="activity-empty">{t("No approvals or follow-ups pending.")}</p>
      )}
      {liveFeedItems.length > 0 && (
        <section className="activity-section" aria-label={t("In progress")}>
          <div className="activity-section-head">
            <h3>
              <Link href="/activity?state=in_progress" className="activity-head-link" onClick={onCloseDrawer}>
                <span>{t("In progress")}</span>
                <span className="todo-count live">{liveFeedItems.length}</span>
                <span className="activity-head-chev" aria-hidden="true">›</span>
              </Link>
              {stalledCount > 0 && (
                <Link href="/activity?state=stalled" className="stalled-chip num" onClick={onCloseDrawer}>
                  {t("{count} stalled").replace("{count}", String(stalledCount))}
                </Link>
              )}
            </h3>
            {liveFeedItems.length > LIVE_PREVIEW && (
              <button
                type="button"
                className="activity-expand"
                aria-expanded={liveExpanded}
                onClick={onToggleLive}
              >
                {liveExpanded
                  ? t("Show fewer")
                  : t("Show {count} more").replace("{count}", String(liveFeedItems.length - LIVE_PREVIEW))}
              </button>
            )}
          </div>
          <ul className="rail-cards">
            {visibleLive.map((item) => (
              <li key={`agent:${item.id}`} className="needrow" data-feed-item={item.id} data-feed-state={item.state}>
                <LiveJobCard
                  item={item}
                  inlineOpen={inlineOpenId === item.id}
                  readOnly={readOnly}
                  onToggleInline={() => onToggleInline(item.id)}
                  onOpen={(opener) => onOpenFeedItem(item, opener)}
                  onSteer={onSteerFeedItem}
                  onCheckStatus={onCheckLiveStatus}
                  onOpenIssue={onOpenIssue}
                  onAsk={onAskFeedItem}
                />
              </li>
            ))}
          </ul>
        </section>
      )}
      <section className="activity-section" aria-label={t("Recent activity")}>
        <div className="activity-section-head">
          <h3 tabIndex={-1} ref={recentHeadingRef}>{t("Recent activity")}</h3>
          <select
            className="activity-filter"
            aria-label={t("Filter recent activity")}
            value={feedFilter}
            onChange={(event) => onFeedFilterChange(event.currentTarget.value as ActivityFilter)}
          >
            <option value="all">{t("All updates")}</option>
            <option value="tickets">{t("Tickets")}</option>
            <option value="workspace">{t("Workspace")}</option>
            {FEED_CATEGORY_ORDER.filter((entry) => entry.key !== "action").map(({ key, label }) => (
              <option key={key} value={key}>{t(label)}</option>
            ))}
          </select>
        </div>
        {agentNotices}
        {recentRows.length > 0 || (feedFilter === "all" && settled.length > 0) ? (
          <ul className="rail-cards">
            {recentRows}
            {feedFilter === "all" && settled.map(renderUnifiedTodoItem)}
          </ul>
        ) : !loading && agentKnown && actionSourcesKnown && (feedFilter !== "all" || decidedCount === 0) && (
          <p className="activity-empty">{t("No activity in this category yet.")}</p>
        )}
        {feedFilter === "all" && permissionHistory}
        {(hasFeedItems || recentRows.length > 0) && (
          <div className="recent-history-foot">
            <Link href="/activity" className="activity-view-all" onClick={onCloseDrawer}>
              {t("View all")} →
            </Link>
          </div>
        )}
      </section>
    </>
  );
}
