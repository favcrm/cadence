import DrawerShell from "../app-shell/shared/DrawerShell";
import { READ_ONLY_COPY } from "../home/AnswerForm";
import { mcpActivityTitle } from "./mcpActivity";
import { isolate, stagedDomain, stagedDomainLabel, titleOf, visible, type StagedWrite } from "./stagedWrite";
import { summarizeWriteDelta, type BatchGuardItem, type BatchPartitionItem } from "./stagedBatchSelect";
import type { DecideResult, Verb } from "./useDecisions";
import type { Say } from "./stagedWriteDetailHelpers";

export interface GroupBatchProgress {
  verb: Verb;
  done: number;
  total: number;
  stoppedReason: string | null;
}

export interface StagedWriteGroupDrawerProps {
  label: string;
  queueLength: number;
  home: boolean;
  write: StagedWrite | null;
  readyRows: readonly BatchPartitionItem[];
  guardRows: readonly BatchGuardItem[];
  pendingReadyRows: readonly BatchPartitionItem[];
  selectedPending: readonly BatchPartitionItem[];
  deselectedIds: ReadonlySet<string>;
  block: string | null;
  readOnly: boolean;
  busy: boolean;
  batchRunning: boolean;
  batchOutcomes: Record<string, { verb: Verb; status: "running" | DecideResult }>;
  batchProgress: GroupBatchProgress | null;
  t: Say;
  onRunBatch: (verb: Verb, clicks: number) => void;
  onSetView: (view: "overview" | "single") => void;
  onSelectAll: () => void;
  onClearAll: () => void;
  onToggleItem: (itemId: string) => void;
  onJumpToItem: (index: number) => void;
  onClose: () => void;
}

function outcomeLabel(status: "running" | DecideResult, verb: Verb, t: Say): string {
  if (status === "running") return verb === "approve" ? t("Applying…") : t("Declining…");
  if (status === "decided") return verb === "approve" ? t("Applied") : t("Declined");
  if (status === "unconfirmed") return t("Unconfirmed");
  if (status === "elsewhere") return t("Decided elsewhere");
  if (status === "refused") return t("Refused");
  if (status === "access") return t("Owner required");
  return t("Unavailable");
}

function rowTitle(itemWrite: StagedWrite | null, fallbackId: string, home: boolean, t: Say): string {
  if (!itemWrite) return fallbackId;
  const itemMcp = home ? itemWrite.customMcp : null;
  const itemActivity = itemMcp?.activity;
  const itemTool = home && (itemWrite.kind === "connected_effect" || itemWrite.kind === "custom_mcp_effect");
  const itemPreviewTitle = itemWrite.customMcp?.preview?.title ?? itemWrite.connected?.preview?.title;
  if (itemActivity) return mcpActivityTitle(itemActivity, t);
  if (itemTool) return visible(itemPreviewTitle ?? itemWrite.customMcp?.tool ?? itemWrite.connected?.slug ?? itemWrite.title);
  return titleOf(itemWrite, t);
}

export function StagedWriteGroupDrawer({
  label,
  queueLength,
  home,
  write,
  readyRows,
  guardRows,
  pendingReadyRows,
  selectedPending,
  deselectedIds,
  block,
  readOnly,
  busy,
  batchRunning,
  batchOutcomes,
  batchProgress,
  t,
  onRunBatch,
  onSetView,
  onSelectAll,
  onClearAll,
  onToggleItem,
  onJumpToItem,
  onClose,
}: StagedWriteGroupDrawerProps) {
  const firstWrite = readyRows[0]?.write ?? guardRows[0]?.write ?? write;
  const groupDomain = firstWrite ? stagedDomain(firstWrite) : "workspace";
  const groupTitle = firstWrite?.app
    ? `${isolate(firstWrite.app)} (${queueLength})`
    : t("{n} requests to review").replace("{n}", String(queueLength));
  const readyCount = pendingReadyRows.length;
  const guardCount = guardRows.length;
  const batchDisabled = block !== null || readOnly || batchRunning || busy;
  const allSelected = pendingReadyRows.length > 0 && selectedPending.length === pendingReadyRows.length;

  return (
    <DrawerShell
      kind="staged"
      modal
      trapFocus
      scrim="board"
      size="md"
      preventClose={batchRunning || busy}
      label={label}
      title={groupTitle}
      subtitle={
        <span className="dx-asked">
          {readyCount > 0
            ? t("{ready} ready to apply · {guard} need individual review")
                .replace("{ready}", String(readyCount))
                .replace("{guard}", String(guardCount))
            : t("{guard} requests require individual review").replace("{guard}", String(guardCount))}
        </span>
      }
      pills={
        <>
          <span className="dx-domain-chip" data-domain={groupDomain}>{t(stagedDomainLabel(groupDomain))}</span>
          <span className="dx-domain-chip num">{queueLength} {t("items")}</span>
        </>
      }
      onClose={onClose}
      foot={
        <>
          <div className="crm-drawer-actions">
            <button
              type="button"
              className="btn btn-sm btn-primary"
              data-batch-apply
              disabled={batchDisabled || selectedPending.length === 0 || undefined}
              aria-busy={(batchRunning && batchProgress?.verb === "approve") || undefined}
              title={block !== null ? t(READ_ONLY_COPY) : undefined}
              onClick={(e) => onRunBatch("approve", e.detail)}
            >
              {batchRunning && batchProgress?.verb === "approve"
                ? t("Applying {done} of {total}…")
                    .replace("{done}", String(batchProgress.done))
                    .replace("{total}", String(batchProgress.total))
                : t("Apply {n} selected").replace("{n}", String(selectedPending.length))}
            </button>
            <button
              type="button"
              className="btn btn-sm"
              data-batch-decline
              disabled={batchDisabled || selectedPending.length === 0 || undefined}
              aria-busy={(batchRunning && batchProgress?.verb === "deny") || undefined}
              title={block !== null ? t(READ_ONLY_COPY) : undefined}
              onClick={(e) => onRunBatch("deny", e.detail)}
            >
              {batchRunning && batchProgress?.verb === "deny"
                ? t("Declining {done} of {total}…")
                    .replace("{done}", String(batchProgress.done))
                    .replace("{total}", String(batchProgress.total))
                : t("Decline {n} selected").replace("{n}", String(selectedPending.length))}
            </button>
            <button type="button" className="btn btn-sm btn-ghost" disabled={batchRunning || undefined} onClick={onClose}>
              {t("Close")}
            </button>
          </div>
          <span className="crm-drawer-note num" aria-live="polite">
            {selectedPending.length} / {pendingReadyRows.length} {t("selected")}
          </span>
        </>
      }
    >
      <div className="dx-group-surface" data-batch-overview>
        <div className="dx-view-seg" role="group" aria-label={t("Review mode")}>
          <button
            type="button"
            className="dx-view-btn"
            data-batch-view="overview"
            aria-pressed="true"
            onClick={() => onSetView("overview")}
          >
            {t("Group summary")}
          </button>
          <button
            type="button"
            className="dx-view-btn"
            data-batch-view="single"
            aria-pressed="false"
            disabled={batchRunning || undefined}
            onClick={() => onSetView("single")}
          >
            {t("Step 1-by-1")}
          </button>
        </div>

        {block !== null && (
          <p className="issue-peek-note warn m-0" role="status">
            {t(READ_ONLY_COPY)}
          </p>
        )}

        {batchProgress && (
          <div
            className={`dx-batch-run-prog${batchProgress.stoppedReason ? " is-stopped" : ""}`}
            role={batchProgress.stoppedReason ? "alert" : "status"}
            data-batch-progress
          >
            <div className="dx-batch-run-meta">
              <span>
                {batchProgress.stoppedReason
                  ? batchProgress.stoppedReason
                  : batchRunning
                    ? t("{verb} {done} of {total}…")
                        .replace("{verb}", batchProgress.verb === "approve" ? t("Applying") : t("Declining"))
                        .replace("{done}", String(batchProgress.done))
                        .replace("{total}", String(batchProgress.total))
                    : t("Completed {done} of {total}.")
                        .replace("{done}", String(batchProgress.done))
                        .replace("{total}", String(batchProgress.total))}
              </span>
              <span className="num">{batchProgress.done}/{batchProgress.total}</span>
            </div>
            <div className="dx-batch-run-track" aria-hidden="true">
              <div
                className="dx-batch-run-fill"
                style={{ width: `${Math.round((batchProgress.done / Math.max(1, batchProgress.total)) * 100)}%` }}
              />
            </div>
          </div>
        )}

        <section className="dx-group-sec" data-batch-ready aria-label={t("Ready to apply")}>
          <header className="dx-group-head">
            <h4>{t("Ready to apply")} ({readyRows.length})</h4>
            {pendingReadyRows.length > 0 && !batchDisabled && (
              <button
                type="button"
                className="dx-group-selall"
                data-batch-toggle-all
                onClick={allSelected ? onClearAll : onSelectAll}
              >
                {allSelected ? t("Clear") : t("Select all")}
              </button>
            )}
          </header>
          {readyRows.length === 0 ? (
            <p className="dx-group-empty">
              {t("No requests in this group qualify for bulk apply. Review each item below individually.")}
            </p>
          ) : (
            <ul className="dx-group-list">
              {readyRows.map((item) => {
                const outcome = batchOutcomes[item.id];
                const isPending = item.write?.status === "pending" && outcome === undefined;
                const checked = isPending && !deselectedIds.has(item.id);
                const title = rowTitle(item.write, item.id, home, t);
                const summary = item.write ? summarizeWriteDelta(item.write, t) : "";
                return (
                  <li
                    key={item.id}
                    className={`dx-group-row${outcome?.status === "decided" ? " is-done" : outcome && outcome.status !== "running" ? " is-warn" : ""}`}
                    data-batch-row={item.id}
                  >
                    <label className="dx-group-checkwrap">
                      <input
                        type="checkbox"
                        className="dx-group-check"
                        checked={checked}
                        disabled={batchDisabled || !isPending}
                        onChange={() => onToggleItem(item.id)}
                        aria-label={title}
                      />
                      <span className="dx-group-copy">
                        <span className="dx-group-title">{title}</span>
                        {summary && <span className="dx-group-delta">{summary}</span>}
                      </span>
                    </label>
                    <div className="dx-group-row-end">
                      {outcome && (
                        <span className="dx-group-outcome" data-outcome={outcome.status}>
                          {outcomeLabel(outcome.status, outcome.verb, t)}
                        </span>
                      )}
                      <button
                        type="button"
                        className="dx-group-inspect"
                        data-batch-inspect={item.id}
                        disabled={batchRunning || undefined}
                        onClick={() => onJumpToItem(item.index)}
                      >
                        {t("Inspect")} ›
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        {guardRows.length > 0 && (
          <section className="dx-group-sec" data-batch-locked aria-label={t("Requires individual review")}>
            <header className="dx-group-head">
              <h4>{t("Requires individual review")} ({guardRows.length})</h4>
            </header>
            <ul className="dx-group-list">
              {guardRows.map((item) => {
                const title = rowTitle(item.write, item.id, home, t);
                return (
                  <li key={item.id} className="dx-group-row dx-guard-card" data-batch-guard={item.id}>
                    <div className="dx-group-copy">
                      <span className="dx-group-title">{title}</span>
                      <span className="dx-guard-reason">{t(item.reason)}</span>
                    </div>
                    <button
                      type="button"
                      className="btn btn-sm dx-guard-btn"
                      data-batch-review-item={item.id}
                      disabled={batchRunning || undefined}
                      onClick={() => onJumpToItem(item.index)}
                    >
                      {t("Review")} ›
                    </button>
                  </li>
                );
              })}
            </ul>
          </section>
        )}
      </div>
    </DrawerShell>
  );
}
