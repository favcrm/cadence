import { useEffect, type ReactNode } from "react";
import { resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import { useTranslate } from "../../lib/locale";
import { isolate, visible } from "../decisions/stagedWrite";
import { ageWords, kindSpec, type HomeNeed } from "./needs";
import { cleanPermissionInline } from "./permissionFormat";
import { formatRailErrorTitle, todoPresentation } from "./railModel";
import { marksFor, useTodoLocal } from "./todoLocal";
import { RailCard } from "./RailCard";

/** The ticket title behind a plan, idea or merge row, once the issue is read. */
function useIssueTitle(need: HomeNeed): string | null {
  const a = need.action;
  const id = a.type === "plan" ? a.epic : a.type === "idea" || a.type === "merge" ? a.issue : null;
  const store = id ? resources.issue(id) : null;
  useEffect(() => {
    if (store) void store.revalidate();
  }, [store]);
  const state = useMaybeResource(store);
  return state?.data && state.data.id === id ? state.data.title : null;
}

/**
 * One pending action. Review and execution controls live in the drawer.
 */
export default function TodoCard({
  need,
  doneText,
  approving = false,
  inlineToggle,
  belowCard,
  onOpen,
}: {
  need: HomeNeed;
  /** What the operator did, once they did it — the card dims. */
  doneText: string | undefined;
  /** True while this staged decision request is in flight. */
  approving?: boolean;
  /** Optional sibling trigger (z-index > stretched title link) such as Quick preview. */
  inlineToggle?: ReactNode;
  /** Optional expanded panel mounted below the card only when open. */
  belowCard?: ReactNode;
  onOpen: (need: HomeNeed, opener: HTMLElement) => void;
}) {
  const t = useTranslate();
  const spec = kindSpec(need);
  const pres = todoPresentation(need);
  const issueTitle = useIssueTitle(need);
  const template = spec.title(need, { issueTitle });
  const rawTitle = need.shortTitle ?? template;
  const formattedError = pres.tone === "fail" ? formatRailErrorTitle(rawTitle) : null;
  const title = formattedError ? formattedError.title : rawTitle;
  const { sent, sending } = marksFor(useTodoLocal(), need);
  const done = doneText !== undefined;
  const action = need.action;

  const rawSource =
    action.type === "permission"
      ? t("Master")
      : action.type === "staged"
        ? (action.app ?? t("Workspace"))
        : t(pres.sourceLabel);

  const stagedDetail = action.type === "staged" ? need.summary ?? action.askedBy ?? null : null;
  const stagedFooterAsker = action.type === "staged" && need.summary && action.askedBy ? action.askedBy : null;
  const stagedExternal = action.type === "staged" && action.external;
  const impact = action.type === "staged" ? action.toolImpact : undefined;

  const batch = action.type === "staged" ? action.batch ?? null : null;
  const batchTone =
    batch?.status === "partial_failed"
      ? ("warn" as const)
      : batch?.status === "running"
        ? ("info" as const)
        : pres.tone;
  const batchKindLabel = batch
    ? batch.status === "partial_failed"
      ? batch.completedCount === 0
        ? t("Paused")
        : t("Partially applied · {done}/{total}")
            .replace("{done}", String(batch.completedCount))
            .replace("{total}", String(batch.totalCount))
      : batch.status === "running"
        ? t("Running · {done}/{total}")
            .replace("{done}", String(batch.completedCount))
            .replace("{total}", String(batch.totalCount))
        : t("Batch · {n}").replace("{n}", String(batch.totalCount))
    : t(pres.kindLabel);
  const showProgress = batch && (batch.status === "running" || batch.status === "partial_failed" || batch.completedCount > 0);
  const samples = batch?.status === "pending" && batch.sampleItems.length > 0 ? batch.sampleItems.slice(0, 3) : null;
  const batchDetails = !done && batch && (showProgress || samples) ? (
    <div className="todo-batch-summary">
      {showProgress && (
        <div
          className="dx-batch-prog-track"
          role="progressbar"
          aria-label={t("Batch progress")}
          aria-valuemin={0}
          aria-valuemax={batch.totalCount}
          aria-valuenow={batch.completedCount}
        >
          <div
            className={`dx-batch-prog-fill${batch.failedCount > 0 ? " warn" : ""}`}
            style={{ width: `${batch.totalCount > 0 ? Math.min(100, Math.round(batch.completedCount * 100 / batch.totalCount)) : 0}%` }}
          />
        </div>
      )}
      {samples && (
        <div className="todo-batch-samples">
          {samples.map((item) => (
            <span key={item.itemKey} className="todo-batch-chip">
              <bdi>{isolate(visible(item.recipient ?? item.label))}</bdi>
            </span>
          ))}
          {batch.totalCount > samples.length && <span className="num">+{batch.totalCount - samples.length}</span>}
        </div>
      )}
    </div>
  ) : undefined;
  const baseSummary = done
    ? doneText
    : action.type === "staged"
      ? (stagedDetail ? <bdi>{isolate(batch ? visible(stagedDetail) : stagedDetail)}</bdi> : undefined)
      : action.type === "permission"
        ? cleanPermissionInline(action.argv)
        : action.type === "merge"
          ? action.verdict ?? need.summary ?? undefined
          : action.type === "answer"
            ? need.summary ?? action.impact ?? undefined
            : action.type === "plan" || action.type === "idea"
              ? need.summary ?? undefined
              : (need.why && need.why !== rawSource ? need.why : null) ?? need.summary ?? undefined;
  const formattedSummary =
    typeof baseSummary === "string" && pres.tone === "fail" ? formatRailErrorTitle(baseSummary) : null;
  const summary = formattedSummary ? formattedSummary.title : baseSummary ?? formattedError?.detail;

  const projectMeta =
    action.type === "staged"
      ? stagedExternal
        ? stagedFooterAsker
          ? <>{t("External")} · <bdi>{isolate(stagedFooterAsker)}</bdi></>
          : t("External")
        : stagedFooterAsker
          ? <bdi>{isolate(stagedFooterAsker)}</bdi>
          : undefined
      : [need.project && need.project !== "all" && need.project !== rawSource ? need.project : null, need.issue]
          .filter(Boolean).join(" · ") || undefined;
  const cardTone = approving ? ("info" as const) : batchTone;
  const status = done ? t("Done") : approving ? t("Approving…") : sending ? t("Sending…") : sent ? t("Sent to Master") : batchKindLabel;

  const detailsNode =
    batchDetails || inlineToggle ? (
      <>
        {batchDetails}
        {inlineToggle}
      </>
    ) : undefined;

  return (
    <li
      className="needrow todo"
      data-need={need.kind}
      data-need-key={need.key}
      data-type={spec.type}
      data-batch-status={batch?.status}
      data-done={done || undefined}
    >
      <RailCard
        className="todo-card"
        titleClassName="todo-hit"
        tone={cardTone}
        live={approving || undefined}
        statusLabel={status}
        source={action.type === "staged" && action.app ? <bdi>{isolate(rawSource)}</bdi> : rawSource}
        age={ageWords(need.age)}
        done={done}
        disabled={done}
        title={<span className="todo-title" title={title}>{action.type === "staged" ? <bdi>{isolate(title)}</bdi> : title}</span>}
        subject={impact && !done && need.summary ? <bdi>{isolate(need.summary)}</bdi> : undefined}
        summary={impact && !done && need.summary ? undefined : summary}
        details={detailsNode}
        meta={impact ?? projectMeta}
        external={stagedExternal}
        onOpen={(event) => {
          if (done) return;
          onOpen(need, event.currentTarget);
        }}
      />
      {belowCard}
    </li>
  );
}
