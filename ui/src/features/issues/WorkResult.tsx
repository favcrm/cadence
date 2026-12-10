import { useContext, useId, useMemo, useRef, type ReactNode } from "react";
import SafeLink from "../../ui/SafeLink";
import Button from "../../ui/Button";
import Md from "../../ui/Md";
import { IconCheck } from "../../ui/icons";
import { fmtTime } from "../../lib/fmt";
import { useLocale } from "../../lib/locale";
import type { IssueDetail, TaskReport } from "../../lib/types";
import { composerBlocked, type LanePayload } from "./lane";
import { WriteGate } from "../auth/WriteGate";
import { isolate } from "../decisions/stagedWrite";
import HostedLocalAssignmentCard from "./HostedLocalAssignmentCard";
import {
  deployRefs,
  hostedAssignmentText,
  latestHostedAssignment,
  mergeState,
  nonPrDedupRefs,
  prRef,
  reportView,
  splitBriefAndAcceptance,
  type IssueTab,
} from "./model";

/** What an operator should do next, derived only from recorded state. */
function nextAction({
  detail,
  lane,
  laneLoading,
  questions,
  verdict,
  checksTotal,
  blocked,
  hosted,
  inspectPr,
  approvalActive = false,
  t,
}: {
  detail: IssueDetail;
  /** Null while the lane resource is loading or failed — not "no lane". */
  lane: LanePayload | null;
  laneLoading: boolean;
  questions: TaskReport[];
  verdict: TaskReport | null;
  checksTotal: number;
  blocked: string | null;
  hosted: boolean;
  inspectPr: boolean;
  approvalActive?: boolean;
  t: (s: string) => string;
}): string {
  if (detail.status === "done" || detail.status === "dropped")
    return t("The issue is closed; nothing is pending here.");
  if (hosted && !lane?.lane) {
    if (detail.blocked) {
      return detail.blocked_reason
        ? `${t("Blocked.")} ${detail.blocked_reason}`
        : t("This item cannot proceed until the block is cleared.");
    }
    if (questions.length > 0)
      return `${t("Answer the open question")} — ${questions[0].body?.split("\n")[0] ?? questions[0].name}`;
    if (verdict?.verdict === "revise")
      return t("The independent review asked for a revision.");
    const latestAssign = latestHostedAssignment(detail);
    const runState = detail.agent_run?.state;
    if (detail.status === "review" || latestAssign?.state === "result" || runState === "finished")
      return t("Review the available evidence and acceptance checks.");
    if (
      latestAssign &&
      (latestAssign.state === "blocked" || latestAssign.state === "failed" || latestAssign.state === "cancelled")
    ) {
      return t("The latest assignment stopped — review Activity or reassign.");
    }
    if (
      runState &&
      (runState === "failed" || runState === "refused" || runState === "stopped" || runState === "no_report")
    ) {
      return t("The latest agent run stopped — review Activity or reassign.");
    }
    if (latestAssign?.state === "running" || runState === "running")
      return t("Check Activity or Evidence for updates on the assignment.");
    if (latestAssign?.state === "waiting")
      return t("Choose who should take this assignment.");
    if (latestAssign?.state === "queued" || runState === "queued")
      return t("Work is queued. Check Activity for updates.");
    if (inspectPr)
      return t("Inspect the linked pull request before starting new work.");
    if (detail.local_assignment && !detail.local_assignment.available && detail.local_assignment.reason !== "not_supported")
      return t("Assignment state unavailable");
    if (checksTotal === 0)
      return t("Add acceptance checks before starting work.");
    if (!detail.owner && !latestAssign && !detail.agent_run?.agent && !detail.agent_run?.agent_name) {
      return approvalActive
        ? t("Inspect the real result and record your approval decision above.")
        : t("Assign an owner before starting work.");
    }
    return t("Review the brief and acceptance checks before starting work.");
  }
  if (checksTotal === 0)
    return t("Add at least one acceptance check — kick off stays blocked until one exists.");
  // `blocked` carries the real reason (write gate or dispatch block); show it.
  if (blocked) return t(blocked);
  if (lane === null)
    return laneLoading
      ? t("Checking lane state…")
      : t("The lane record is unavailable — check the lane card for its state.");
  const view = lane.lane;
  if (!view) return t("Kick off a lane to start the work.");
  if (view.state === "fenced")
    return t("Unfence or reassign the lane — the controls are on the lane card.");
  if (view.state === "quota" || view.state === "rate-limited")
    return t("The lane cannot take a turn — reassign is the suggested recovery.");
  if (questions.length > 0)
    return `${t("Answer the open question")} — ${questions[0].body?.split("\n")[0] ?? questions[0].name}`;
  if (verdict?.verdict === "revise")
    return t("The independent review asked for a revision — send an instruction in the conversation.");
  if (view.state === "busy")
    return t("The lane is working — ask for status or wait for the next report.");
  return t("Inspect the result below and leave feedback in the conversation.");
}

/**
 * Issue Overview cards: Next Action, Brief & Scope, Acceptance/Deliverable
 * checklist, and conditional worker Result card.
 */
export function WorkResult({
  detail,
  lane,
  laneLoading = false,
  checksDone,
  checksTotal,
  checklistVisible = true,
  canEditDescription = false,
  onEditDescription,
  blocked,
  approvalActive = false,
  hosted = false,
  canLocalDispatch = false,
  readOnly = false,
  codeDelivery,
  tabHref,
  onCompose,
  onAssignmentMutated,
  onToast,
  children,
  onOpen,
}: {
  detail: IssueDetail;
  lane: LanePayload | null;
  laneLoading?: boolean;
  checksDone: number;
  checksTotal: number;
  checklistVisible?: boolean;
  canEditDescription?: boolean;
  onEditDescription?: () => void;
  blocked: string | null;
  approvalActive?: boolean;
  hosted?: boolean;
  canLocalDispatch?: boolean;
  readOnly?: boolean;
  codeDelivery: boolean;
  tabHref: (tab: IssueTab) => string;
  onCompose: (mode: "ask" | "instruct") => void;
  onAssignmentMutated?: () => void;
  onToast?: (msg: string) => void;
  children?: ReactNode;
  onOpen: (id: string) => void;
}) {
  const { t, formatNumber } = useLocale();
  const checklistRef = useRef<HTMLElement>(null);
  const checklistId = useId();
  const writeBlock = useContext(WriteGate);
  const view = reportView(detail.reports ?? []);
  const pr = prRef(detail.refs);
  const merge = mergeState(detail, pr);
  const deploys = deployRefs(detail.refs);
  const totalFilesAndLinks = (detail.artifacts?.length ?? 0) + nonPrDedupRefs(detail.refs).length;
  const latest = view.latest;
  const verdict = view.verdict;
  const laneView = lane?.lane ?? null;
  const workerOwn = latest?.agent && laneView?.agent === latest.agent;
  const feedbackBlocked = composerBlocked(laneView?.state) || writeBlock != null;
  const latestAssignment = latestHostedAssignment(detail);
  const { brief, items } = useMemo(
    () => splitBriefAndAcceptance(detail.body, detail.title),
    [detail.body, detail.title],
  );
  const effectiveDone = items.length > 0 ? items.filter((item) => item.checked).length : checksDone;
  const effectiveTotal = items.length > 0 ? items.length : checksTotal;
  const checkPct = effectiveTotal > 0 ? Math.min(100, Math.round((effectiveDone / effectiveTotal) * 100)) : 0;
  const isClosed = detail.status === "done" || detail.status === "dropped";
  const hasBrief = brief.trim().length > 0;
  const hasResultContent = Boolean(
    latest ||
      (latestAssignment && (latestAssignment.text || latestAssignment.deliverable)) ||
      deploys.length > 0 ||
      laneView,
  );

  const assignmentLabel = laneView
    ? `${laneView.agent} · ${laneView.state}`
    : hosted
      ? hostedAssignmentText(detail, t)
      : lane === null
        ? laneLoading
          ? t("Checking lane…")
          : t("Lane state unavailable")
        : t("No lane yet");

  const actionCta = approvalActive ? (
    <Button variant="primary" size="sm" href={tabHref("approve")}>
      {t("Open Review & Approve")}
    </Button>
  ) : pr?.href && merge.kind !== "merged" ? (
    <SafeLink className="btn btn-sm" warnClassName="btn btn-sm" href={pr.href}>
      {`${t("Inspect")} ${pr.label}`}
    </SafeLink>
  ) : pr && merge.kind !== "merged" ? (
    <Button size="sm" href={tabHref("pr")}>
      {`${t("Inspect")} ${pr.label}`}
    </Button>
  ) : detail.status === "review" && totalFilesAndLinks > 0 ? (
    <Button size="sm" href={tabHref("evidence")}>
      {t("Open Files & Links")}
    </Button>
  ) : null;

  return (
    <div className="issue-overview grid grid-cols-[minmax(0,1fr)] gap-4" data-testid="work-result">
      <section
        className={`issue-card issue-next-action-card ${isClosed ? "issue-next-action-card-closed" : ""} grid gap-2.5`.trim()}
      >
        <h2
          className={`text-micro font-semibold uppercase tracking-wider m-0 ${
            isClosed ? "text-ink-400" : "text-accent"
          }`}
        >
          {isClosed ? t("Status") : t("Next action")}
        </h2>
        <p className="text-cardtitle font-medium text-ink-100 m-0">
          {nextAction({
            detail,
            lane,
            laneLoading,
            questions: view.questions,
            verdict,
            checksTotal: effectiveTotal,
            blocked,
            hosted,
            inspectPr: pr !== null && merge.kind !== "merged",
            approvalActive,
            t,
          })}
        </p>
        <div className="flex flex-wrap items-center gap-3">
          {actionCta}
          <dl className="flex flex-wrap items-baseline gap-x-1.5 gap-y-0.5 text-label m-0">
            <dt className="text-ink-400">{hosted && !laneView ? t("Assignment") : t("Lane")}:</dt>
            <dd className="m-0 text-ink-200">
              <bdi>{isolate(assignmentLabel)}</bdi>
            </dd>
          </dl>
        </div>
        {hosted && !laneView && latestAssignment && (
          <HostedLocalAssignmentCard
            issueId={detail.id}
            assignment={latestAssignment}
            canLocalDispatch={canLocalDispatch}
            readOnly={readOnly}
            onMutated={onAssignmentMutated}
            onToast={onToast}
          />
        )}
      </section>

      <section className="issue-card grid grid-cols-[minmax(0,1fr)] gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2 pb-2 border-b border-ink-850">
          <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
            {t("Brief & Scope")}
          </h2>
          {canEditDescription && onEditDescription && checklistVisible && hasBrief && (
            <Button size="sm" variant="ghost" onClick={onEditDescription}>
              {t("Edit")}
            </Button>
          )}
        </div>
        {!checklistVisible ? (
          children
        ) : hasBrief ? (
          <div className="issue-description issue-reader min-w-0 max-w-[82ch] text-body text-ink-300">
            <Md text={brief} onOpen={onOpen} />
          </div>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-2 text-secondary text-ink-500">
            <span>{t("No brief added yet.")}</span>
            {canEditDescription && onEditDescription && (
              <Button size="sm" variant="ghost" onClick={onEditDescription}>
                {t("Add brief")}
              </Button>
            )}
          </div>
        )}
      </section>

      {items.length > 0 && checklistVisible && (
        <section
          ref={checklistRef}
          id={checklistId}
          tabIndex={-1}
          className="issue-card grid grid-cols-[minmax(0,1fr)] gap-3"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
              {codeDelivery ? t("Acceptance checklist") : t("Deliverable checklist")}
            </h2>
            <div className="inline-flex items-center gap-2 text-label text-ink-400">
              <span className="num">
                {formatNumber(effectiveDone)} / {formatNumber(effectiveTotal)}
              </span>
              <span className="issue-progress-track" aria-hidden="true">
                <span className="issue-progress-fill" style={{ width: `${checkPct}%` }} />
              </span>
            </div>
          </div>
          <ul className="issue-check-list m-0 p-0 list-none grid gap-2">
            {items.map((item, idx) => (
              <li
                key={`${idx}-${item.text}`}
                className={`issue-check-row ${item.checked ? "issue-check-row-done" : ""}`.trim()}
              >
                <span className="issue-check-box" aria-hidden="true">
                  {item.checked ? <IconCheck size={12} /> : null}
                </span>
                <div className="issue-check-text min-w-0 flex-1 text-secondary">
                  <Md text={item.text} onOpen={onOpen} />
                </div>
                <span className="sr-only">{item.checked ? t("Checked") : t("Unchecked")}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {hasResultContent && (
        <section className="issue-card grid grid-cols-[minmax(0,1fr)] gap-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
              {t("Result")}
            </h2>
            {latest && (
              <span
                className={`chip ${
                  latest.kind === "blocked" || latest.error
                    ? "bg-warn/15 text-warn"
                    : "bg-info/15 text-info"
                }`}
              >
                {latest.kind === "done"
                  ? t("Worker reported done")
                  : latest.kind === "question"
                    ? t("Worker asked a question")
                    : latest.kind === "blocked"
                      ? t("Worker reported blocked")
                      : `${t("Report")}: ${latest.kind ?? "report"}`}
              </span>
            )}
          </div>
          {latest ? (
            <>
              <p className="text-secondary text-ink-300 m-0">
                {`${latest.agent ?? t("unknown agent")}${
                  workerOwn ? ` (${t("the bound agent")})` : ""
                }${latest.at ? ` · ${fmtTime(latest.at)}` : ""}`}
              </p>
              {latest.body && (
                <div className="issue-reader max-w-[84ch] text-secondary text-ink-300">
                  <Md text={latest.body} onOpen={onOpen} />
                </div>
              )}
              {latest.error && <p className="text-fail m-0">{latest.error}</p>}
            </>
          ) : latestAssignment && (latestAssignment.text || latestAssignment.deliverable) ? (
            <>
              <p className="text-secondary text-ink-300 m-0">
                <bdi>{isolate(latestAssignment.target ?? detail.owner ?? t("Assigned"))}</bdi>
                {` · ${t(latestAssignment.state)}${
                  latestAssignment.updated_at ? ` · ${fmtTime(latestAssignment.updated_at)}` : ""
                }`}
              </p>
              {latestAssignment.text && (
                <div className="issue-reader max-w-[84ch] text-secondary text-ink-300">
                  <Md text={latestAssignment.text} onOpen={onOpen} />
                </div>
              )}
              {latestAssignment.deliverable && (latestAssignment.deliverable.ref || latestAssignment.deliverable.title) && (
                <p className="text-secondary text-ink-200 m-0">
                  {`${t("Deliverable")}: `}
                  {latestAssignment.deliverable.type === "link" && latestAssignment.deliverable.ref ? (
                    <SafeLink className="lnk" href={latestAssignment.deliverable.ref}>
                      {latestAssignment.deliverable.title ?? latestAssignment.deliverable.ref}
                    </SafeLink>
                  ) : (
                    <bdi>
                      {isolate(
                        latestAssignment.deliverable.title
                          ? `${latestAssignment.deliverable.title}${
                              latestAssignment.deliverable.ref ? ` (${latestAssignment.deliverable.ref})` : ""
                            }`
                          : latestAssignment.deliverable.ref,
                      )}
                    </bdi>
                  )}
                </p>
              )}
            </>
          ) : null}
          {deploys.length > 0 && (
            <ul className="issue-output-links m-0 p-0 grid gap-1.5">
              {deploys.map((r, i) => (
                <li key={`dep-${i}`} className="num">
                  <SafeLink className="lnk" href={r.url}>
                    {r.label ?? r.url ?? r.kind}
                  </SafeLink>
                </li>
              ))}
            </ul>
          )}
          {laneView && (
            <div className="flex flex-wrap items-center gap-2">
              <Button variant="primary" disabled={feedbackBlocked} onClick={() => onCompose("instruct")}>
                {t("Leave feedback in the conversation")}
              </Button>
            </div>
          )}
          {laneView && composerBlocked(laneView.state) && (
            <p className="text-secondary text-ink-400 m-0">
              {t("Feedback is unavailable for this lane state. Open Conversation to read its history; recovery controls, when available, are on the lane card.")}
            </p>
          )}
          {(latest || (latestAssignment && (latestAssignment.text || latestAssignment.deliverable))) && (
            <p className="text-micro text-ink-500 m-0">
              {codeDelivery
                ? t("A worker report is the agent's own statement — not operator approval, not a merge, not a deployment.")
                : t("A worker report is the agent's own statement — not operator approval.")}
            </p>
          )}
        </section>
      )}
    </div>
  );
}
