import { useLocale } from "../../lib/locale";
import type { IssueDetail } from "../../lib/types";
import Link from "../../ui/Link";
import SafeLink from "../../ui/SafeLink";
import { isolate, outcomeOf, type StagedWrite } from "../decisions/stagedWrite";
import { type LanePayload } from "./lane";
import {
  hostedAssignmentText,
  matchingStagedActions,
  mergeState,
  nonPrDedupRefs,
  prRef,
  reportView,
  verdictStale,
  type IssueTab,
} from "./model";

export function ReadinessCard({
  detail,
  checksDone,
  checksTotal,
  codeDelivery,
  approvalActive,
  hosted,
  lane,
  stagedActions,
  tabHref,
}: {
  detail: IssueDetail;
  checksDone: number;
  checksTotal: number;
  codeDelivery: boolean;
  approvalActive: boolean;
  hosted: boolean;
  lane: LanePayload | null;
  stagedActions?: readonly StagedWrite[];
  tabHref: (tab: IssueTab) => string;
}) {
  const { t, formatNumber } = useLocale();
  const pr = prRef(detail.refs);
  const merge = mergeState(detail, pr);
  const verdict = reportView(detail.reports ?? []).verdict;
  const stale = verdict ? verdictStale(verdict, detail) : false;
  const totalFilesAndLinks = (detail.artifacts?.length ?? 0) + nonPrDedupRefs(detail.refs).length;
  const checkPct = checksTotal > 0 ? Math.min(100, Math.round((checksDone / checksTotal) * 100)) : 0;

  const approvalHeads = detail.approvals?.heads ?? [];
  const inForceHeads = approvalHeads.filter((h) => h.state === "in-force");
  const stagedMatches = matchingStagedActions(detail.id, stagedActions);
  const approvalsUnavailable = Boolean(detail.approvals && !detail.approvals.available);
  const appliedStaged = stagedMatches.some((s) => outcomeOf(s) === "applied");
  const pendingStaged = stagedMatches.some((s) => outcomeOf(s) === "pending");

  let approvalLabel = t("None");
  let approvalToneClass = "text-ink-400";
  if (approvalsUnavailable && inForceHeads.length === 0 && stagedMatches.length === 0) {
    approvalLabel = t("Unavailable");
    approvalToneClass = "text-warn";
  } else if (inForceHeads.length > 0 || detail.deliverable?.status === "approved" || appliedStaged) {
    approvalLabel = t("Approved");
    approvalToneClass = "text-ok";
  } else if (approvalActive || pendingStaged) {
    approvalLabel = t("Pending");
    approvalToneClass = "text-warn";
  } else if (detail.deliverable?.status === "changes_requested") {
    approvalLabel = t("Changes requested");
    approvalToneClass = "text-warn";
  }

  let mergeLabel = t("None");
  let mergeToneClass = "text-ink-400";
  if (merge.kind === "merged") {
    mergeLabel = t("Merged");
    mergeToneClass = "text-ok";
  } else if (merge.kind === "pr_linked") {
    mergeLabel = t("PR linked");
    mergeToneClass = "text-ink-200";
  } else if (merge.kind === "not_default") {
    mergeLabel = t("Not on default");
    mergeToneClass = "text-warn";
  } else if (merge.kind === "unknown") {
    mergeLabel = t("Unknown");
    mergeToneClass = "text-warn";
  }

  return (
    <section className="issue-rail-card grid gap-3" aria-label={t("Readiness")}>
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-cardtitle font-semibold text-ink-100 m-0">{t("Readiness")}</h2>
        {checksTotal > 0 && (
          <span className="num text-label text-ink-400">
            {formatNumber(checksDone)}/{formatNumber(checksTotal)}
          </span>
        )}
      </div>

      {checksTotal > 0 && (
        <span className="issue-progress-track w-full" aria-hidden="true">
          <span className="issue-progress-fill" style={{ width: `${checkPct}%` }} />
        </span>
      )}

      <dl className="issue-readiness-list m-0 grid gap-2">
        {(codeDelivery || pr !== null) && (
          <div className="issue-readiness-row">
            <dt>{t("Pull request")}</dt>
            <dd>
              {pr?.href ? (
                <SafeLink className="lnk num" href={pr.href}>
                  {pr.label}
                </SafeLink>
              ) : pr ? (
                <Link className="lnk num" href={tabHref("pr")}>
                  {pr.label}
                </Link>
              ) : (
                <span className="text-warn">{t("Missing")}</span>
              )}
            </dd>
          </div>
        )}

        <div className="issue-readiness-row">
          <dt>{t("Approval gate")}</dt>
          <dd>
            {approvalActive ? (
              <Link className={`lnk ${approvalToneClass}`} href={tabHref("approve")}>
                {approvalLabel}
              </Link>
            ) : (
              <span className={approvalToneClass}>{approvalLabel}</span>
            )}
          </dd>
        </div>

        {(codeDelivery || verdict !== null) && (
          <div className="issue-readiness-row">
            <dt>{t("Review")}</dt>
            <dd>
              {!verdict ? (
                <span className="text-ink-400">{t("Pending")}</span>
              ) : stale ? (
                <span className="text-warn">{t("Stale")}</span>
              ) : verdict.verdict === "pass" ? (
                <span className="text-ok">{t("Passed")}</span>
              ) : (
                <span className="text-warn">{t("Revise")}</span>
              )}
            </dd>
          </div>
        )}

        {codeDelivery && (
          <div className="issue-readiness-row">
            <dt>{t("Merge")}</dt>
            <dd>
              <span className={mergeToneClass}>{mergeLabel}</span>
            </dd>
          </div>
        )}

        <div className="issue-readiness-row">
          <dt>{t("Files & links")}</dt>
          <dd>
            <Link className="lnk num" href={tabHref("evidence")}>
              {totalFilesAndLinks > 0
                ? `${formatNumber(totalFilesAndLinks)} ${t(totalFilesAndLinks === 1 ? "item" : "items")} →`
                : t("None")}
            </Link>
          </dd>
        </div>

        {hosted && !lane?.lane && (
          <div className="issue-readiness-row">
            <dt>{t("Assignment")}</dt>
            <dd className="text-ink-200">
              <bdi>{isolate(hostedAssignmentText(detail, t))}</bdi>
            </dd>
          </div>
        )}
      </dl>

      {(approvalsUnavailable || approvalHeads.length > 0 || stagedMatches.length > 0) && (
        <div className="grid gap-1.5 pt-2 border-t border-ink-800">
          {approvalsUnavailable && (
            <p className="m-0 text-micro text-warn">{t("Approval records could not be read.")}</p>
          )}
          {(approvalHeads.length > 0 || stagedMatches.length > 0) && (
            <ul className="issue-readiness-records m-0 p-0 list-none grid gap-1 text-micro text-ink-300">
              {approvalHeads.map((head) => (
                <li key={`${head.repo}#${head.pr}@${head.head_sha}`} className="num">
                  <span>{`${head.repo} #${head.pr} @ ${head.head_sha.slice(0, 12)}`}</span>
                  {" · "}
                  <span>{t(head.state)}</span>
                </li>
              ))}
              {stagedMatches.map((item) => (
                <li key={item.id}>
                  <bdi>{isolate(item.title)}</bdi>
                  {" · "}
                  <span className="num">{t(outcomeOf(item))}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}
