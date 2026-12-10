import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api, ApiError, type HostedApprovalRequest, type WriteResp } from "../../lib/api";
import { useTranslate } from "../../lib/localeText";
import { lastApprovalRequestError } from "../../lib/hostedGate";
import { resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import type { IssueDetail, PendingApprovalSummary } from "../../lib/types";
import { Button } from "../../ui/Button";
import Md from "../../ui/Md";
import SafeLink from "../../ui/SafeLink";
import { prTarget } from "../home/ApproveHead";
import { HostedGateBody, useHostedGateActions, useHostedMergeGate } from "../home/HostedMergeGate";
import DeliverableCard from "./DeliverableCard";
import { ApprovalWorkbenchSkeleton } from "./IssueSkeleton";
import { acceptanceItems, dedupRefs, prRef, stripDuplicateLeadTitle } from "./model";
import { formatTicketOwner } from "./ownerFormat";

const IMAGE_ARTIFACT_RE = /\.(?:png|jpe?g|webp|gif|svg)$/i;
const MAX_INLINE_FILES = 8;

function resolvePrSpec(
  detail: IssueDetail,
  request: HostedApprovalRequest | null,
  approvalId?: string | null,
): string | null {
  if (request) return `${request.repo}#${request.pr}`;
  if (detail.pending_approval) return `${detail.pending_approval.repo}#${detail.pending_approval.pr}`;
  if (approvalId) return prRef(detail.refs)?.href ?? null;
  return null;
}

export function hasActiveApprovalWorkbench(detail: IssueDetail, approvalId?: string | null): boolean {
  return Boolean((approvalId && approvalId.trim()) || detail.pending_approval || detail.deliverable);
}

export function workbenchRendersDeliverable(
  detail: IssueDetail,
  approvalId: string | null | undefined,
  hosted: boolean,
): boolean {
  if (!detail.deliverable) return false;
  if (hosted && (approvalId || detail.pending_approval)) return false;
  return true;
}

type TranslateFn = (key: string) => string;

export function formatReviewKind(kind: string | null | undefined, t: TranslateFn): string {
  const norm = (kind ?? "").trim().toLowerCase();
  if (!norm) return t("Review");
  if (norm === "standards" || norm === "pr-standards") return t("Standards review");
  if (norm === "spec-security" || norm === "spec" || norm === "security") return t("Spec & Security review");
  if (norm === "browser-qa" || norm === "qa") return t("Browser QA");
  return norm.replace(/[-_]+/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());
}

export function formatDeliveryPolicy(deliveryClass: string | null | undefined, t: TranslateFn): string {
  const norm = (deliveryClass ?? "").trim().toLowerCase();
  if (!norm) return "—";
  if (norm === "strict") return t("Protected review");
  if (norm === "consequential") return t("Standard review");
  if (norm === "routine") return t("Routine");
  return deliveryClass ?? "—";
}

function normalizeTitleComparison(text: string): string {
  return text
    .toLowerCase()
    .replace(/^[a-z]+-\d+\s*[:·-]\s*/i, "")
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

export function dedupTitle(candidate: string | null | undefined, issueTitle: string): string | null {
  const trimmed = candidate?.trim();
  if (!trimmed) return null;
  const a = normalizeTitleComparison(trimmed);
  const b = normalizeTitleComparison(issueTitle);
  if (!a) return null;
  if (a === b || (b.length >= 16 && (a.includes(b) || b.includes(a)))) return null;
  return trimmed;
}

export function plainMarkdownExcerpt(md: string | null | undefined, maxLen = 120): string {
  if (!md) return "";
  const lines = md
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => {
      if (!line) return false;
      return !/^#{1,6}\s+(?:verdict\b|spec\/security review\b|summary\b|concrete blockers\b|evidence\b|acceptance[- ]criterion verification\b)/i.test(line);
    })
    .map((line) => line.replace(/^#{1,6}\s+/, "").replace(/^[-*+]\s+/, ""));
  const joined = lines
    .join(" ")
    .replace(/[`*_~]/g, "")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
  if (!joined) return "";
  if (joined.length <= maxLen) return joined;
  const cut = joined.slice(0, maxLen);
  const lastSpace = cut.lastIndexOf(" ");
  const trimmed = (lastSpace > maxLen * 0.5 ? cut.slice(0, lastSpace) : cut).replace(/[.,;:!?…]+$/, "").trim();
  return `${trimmed}…`;
}

function formatDeliverableStatus(status: string, t: TranslateFn): string {
  if (status === "approved") return t("Approved");
  if (status === "changes_requested") return t("Changes requested");
  return t("Pending review");
}

function formatEpochSeconds(seconds: number | null | undefined): string | null {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds <= 0) return null;
  const d = new Date(seconds * 1000);
  if (Number.isNaN(d.getTime())) return null;
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function approvalErrorMessage(err: unknown, t: TranslateFn): string {
  if (err instanceof ApiError) {
    if (err.status === 404) return t("Approval request was not found or has expired.");
    if (err.status === 501) return t("Approval requests are not supported on this board yet.");
    if (err.status === 401 || err.status === 403) return err.message || t("You do not have access to inspect this approval request.");
    return err.message;
  }
  return t("Could not load approval request details.");
}

export function IssueApprovalWorkbench({
  detail,
  approvalId = null,
  hosted,
  readOnly,
  onUpdated,
  onRefresh,
  contextRail,
  contextRailId,
}: {
  detail: IssueDetail;
  approvalId?: string | null;
  hosted: boolean;
  readOnly: boolean;
  onUpdated: (resp: WriteResp, verb: string) => void;
  onRefresh: () => void;
  contextRail?: ReactNode;
  contextRailId?: string;
}) {
  const t = useTranslate();
  const tRef = useRef(t);
  tRef.current = t;
  const normalizedApprovalId = approvalId?.trim() || null;
  const [showAllFiles, setShowAllFiles] = useState(false);
  const [expandedReviews, setExpandedReviews] = useState<Set<string>>(() => new Set(["__checks__"]));
  const [rejectOpen, setRejectOpen] = useState(false);
  const [rejectReason, setRejectReason] = useState("");
  const [rejectBusy, setRejectBusy] = useState(false);
  const [rejectError, setRejectError] = useState<string | null>(null);

  const lookupId = normalizedApprovalId ?? detail.pending_approval?.id ?? null;

  useEffect(() => {
    setShowAllFiles(false);
    setExpandedReviews(new Set(["__checks__"]));
    setRejectOpen(false);
    setRejectReason("");
    setRejectError(null);
  }, [detail.id, normalizedApprovalId]);

  const requestResource = useMemo(
    () => (hosted && lookupId ? resources.approvalRequest(lookupId) : null),
    [hosted, lookupId],
  );
  const requestState = useMaybeResource(requestResource);

  useEffect(() => {
    if (requestResource) void requestResource.revalidate();
  }, [requestResource]);

  const request: HostedApprovalRequest | null = requestState?.data ?? null;
  const requestError =
    hosted && lookupId && normalizedApprovalId && requestState?.error && !requestState.data
      ? approvalErrorMessage(lastApprovalRequestError(lookupId) ?? new Error(requestState.error), tRef.current)
      : null;

  const activeSummary: PendingApprovalSummary | null = detail.pending_approval ?? null;
  const prSpec = resolvePrSpec(detail, request, normalizedApprovalId);
  const parsedPr = useMemo(() => prTarget(prSpec), [prSpec]);
  const targetHead = request?.head ?? activeSummary?.head ?? null;

  const codeMode = hosted && parsedPr !== null;
  const gate = useHostedMergeGate({
    enabled: codeMode,
    pr: prSpec,
    head: targetHead,
    issue: detail.id,
    project: detail.project,
  });
  const effectiveHead = gate.card?.details.head_sha ?? targetHead ?? null;
  const managedTarget =
    parsedPr && effectiveHead
      ? {
          project: detail.project,
          issue: detail.id,
          repo: parsedPr.repo,
          pr: parsedPr.number,
          head: effectiveHead,
        }
      : undefined;
  const actions = useHostedGateActions({
    gate,
    block: readOnly,
    onSentBack: () => {
      if (requestResource) void requestResource.refresh();
      if (gate.card?.issue !== detail.id) onRefresh();
    },
    target: managedTarget,
    onChange: () => {
      if (requestResource) void requestResource.refresh();
      if (gate.card?.issue !== detail.id) onRefresh();
    },
  });

  async function submitRejectRequest() {
    const id = request?.id ?? activeSummary?.id;
    if (!id || rejectBusy) return;
    setRejectBusy(true);
    setRejectError(null);
    try {
      const res = await api.rejectApprovalRequest(id, rejectReason);
      requestResource?.write(() => res.request);
      setRejectOpen(false);
      setRejectReason("");
      onRefresh();
    } catch (err) {
      setRejectError(err instanceof Error ? err.message : t("Could not reject approval request."));
    } finally {
      setRejectBusy(false);
    }
  }

  const toggleReviewRow = (rowId: string) => {
    setExpandedReviews((prev) => {
      const next = new Set(prev);
      if (next.has(rowId)) next.delete(rowId);
      else next.add(rowId);
      return next;
    });
  };

  const prUrl =
    gate.card?.pr_url ??
    (parsedPr ? `https://github.com/${parsedPr.repo}/pull/${parsedPr.number}` : null);
  const changedFiles = gate.card?.details.changed_files ?? [];
  const visibleFiles = showAllFiles ? changedFiles : changedFiles.slice(0, MAX_INLINE_FILES);
  const countedVerdicts = gate.card?.details.counted_verdicts ?? [];
  const checkProofs = gate.card?.details.check_proofs ?? [];
  const prBodyExcerpt = gate.card?.details.pr_body_excerpt ?? null;
  const browserQaExcerpt = gate.card?.details.browser_qa_excerpt ?? null;
  const hasInlineInspection = Boolean(
    prBodyExcerpt ||
      changedFiles.length > 0 ||
      browserQaExcerpt ||
      countedVerdicts.length > 0 ||
      checkProofs.length > 0,
  );

  const reqState = request?.state ?? (activeSummary ? "pending" : null);
  const reqCode = request?.short_code ?? activeSummary?.short_code ?? null;
  const reqSummaryText = dedupTitle(request?.summary ?? activeSummary?.summary ?? null, detail.title);
  const reqExpiresText = formatEpochSeconds(request?.expires_at ?? activeSummary?.expires_at);
  const canRejectRequest = !readOnly && reqState === "pending" && Boolean(request?.id ?? activeSummary?.id);

  const delivRefs = useMemo(
    () => dedupRefs(detail.refs).filter((r) => r.kind === "url" || r.kind === "note"),
    [detail.refs],
  );
  const criteria = useMemo(() => acceptanceItems(detail.body ?? ""), [detail.body]);

  const quietContextDisclosure = contextRail ? (
    <details id={contextRailId} tabIndex={-1} className="iaw-quiet-disclosure">
      <summary>
        <span>{t("Issue fields & relations")}</span>
        <span className="iaw-quiet-meta num">
          {t(detail.status)} · {t(detail.priority)}
        </span>
      </summary>
      <div className="iaw-quiet-body">{contextRail}</div>
    </details>
  ) : null;

  if (codeMode && parsedPr) {
    const distinctPrTitle = dedupTitle(gate.card?.title, detail.title);
    const scopeMetric =
      changedFiles.length > 0 || (gate.card?.details.changed_lines !== undefined && gate.card.details.changed_lines !== null)
        ? `${changedFiles.length > 0 ? `${changedFiles.length} ${t(changedFiles.length === 1 ? "file" : "files")}` : ""}${changedFiles.length > 0 && gate.card?.details.changed_lines != null ? " · " : ""}${gate.card?.details.changed_lines != null ? `${gate.card.details.changed_lines} ${t(gate.card.details.changed_lines === 1 ? "line" : "lines")}` : ""}`
        : "—";
    const qaLines = browserQaExcerpt ? browserQaExcerpt.body.split(/\r?\n/).filter((l) => l.trim()).length : 0;
    const qaVerbose = Boolean(browserQaExcerpt && (browserQaExcerpt.body.length > 260 || qaLines > 4));
    const qaOverview = browserQaExcerpt ? plainMarkdownExcerpt(browserQaExcerpt.body, 140) : "";

    return (
      <section className="iaw-workbench" aria-label={t("Review & approval workbench")}>
        <div className="iaw-layout">
          <div className="iaw-evidence">
            {requestError && (
              <div className="iaw-notice iaw-notice-warn" role="status">
                {requestError}
              </div>
            )}

            <section className="iaw-card" aria-label={t("Outcome and impact")}>
              <div className="iaw-card-head">
                <span className="slabel">
                  {t("Pull request")} · #{parsedPr.number}
                </span>
                {prUrl && (
                  <SafeLink href={prUrl} className="lnk num text-label shrink-0">
                    PR #{parsedPr.number} ↗
                  </SafeLink>
                )}
              </div>

              {distinctPrTitle && (
                <p className="text-cardtitle font-medium text-ink-100 mt-0 mb-3">
                  {distinctPrTitle}
                </p>
              )}

              <div className="iaw-impact-strip">
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Scope")}</div>
                  <div className="iaw-impact-v num">{scopeMetric}</div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Repository")}</div>
                  <div className="iaw-impact-v num">{parsedPr.repo}</div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Pinned commit")}</div>
                  <div className="iaw-impact-v num" title={effectiveHead ?? undefined}>
                    {effectiveHead ? effectiveHead.slice(0, 7) : "—"}
                  </div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Policy")}</div>
                  <div className="iaw-impact-v">
                    {formatDeliveryPolicy(gate.card?.details.delivery_class, t)}
                  </div>
                </div>
              </div>
            </section>

            <section className="iaw-card" aria-label={t("Deliverable & inspection")}>
              {gate.loading && !gate.card ? (
                <ApprovalWorkbenchSkeleton embedded />
              ) : (
                <div className="iaw-sections">
                  {prBodyExcerpt && (
                    <div className="iaw-block">
                      <div className="iaw-block-label">{t("PR summary")}</div>
                      <div className="iaw-md">
                        <Md text={stripDuplicateLeadTitle(prBodyExcerpt, detail.title)} />
                      </div>
                    </div>
                  )}

                  {browserQaExcerpt && (
                    <div className="iaw-block">
                      <div className="flex flex-wrap items-center justify-between gap-2 mb-1.5">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="iaw-block-label m-0">
                            {t("Browser QA")}
                            {browserQaExcerpt.author ? ` · ${browserQaExcerpt.author}` : ""}
                          </span>
                          <span className="iaw-pill iaw-pill-ok">{t("Report attached")}</span>
                        </div>
                        {browserQaExcerpt.url && (
                          <SafeLink href={browserQaExcerpt.url} className="lnk text-micro">
                            {t("View QA comment")} ↗
                          </SafeLink>
                        )}
                      </div>
                      {qaVerbose ? (
                        <>
                          {qaOverview && (
                            <p className="text-label text-ink-300 mt-0 mb-2">{qaOverview}</p>
                          )}
                          <details className="iaw-qa-details">
                            <summary className="text-micro font-medium text-ink-200">
                              {t("Inspect full Browser QA report")}
                            </summary>
                            <div className="iaw-md mt-2">
                              <Md text={browserQaExcerpt.body} />
                            </div>
                          </details>
                        </>
                      ) : (
                        <div className="iaw-md">
                          <Md text={browserQaExcerpt.body} />
                        </div>
                      )}
                    </div>
                  )}

                  {changedFiles.length > 0 && (
                    <div className="iaw-block">
                      <div className="flex items-center justify-between gap-2 mb-1.5">
                        <span className="iaw-block-label m-0">
                          {t("Changed files")} ({changedFiles.length})
                        </span>
                        {changedFiles.length > MAX_INLINE_FILES && (
                          <button
                            type="button"
                            className="lnk text-micro"
                            onClick={() => setShowAllFiles((v) => !v)}
                          >
                            {showAllFiles
                              ? t("Show fewer")
                              : t("Show all {n} files").replace("{n}", String(changedFiles.length))}
                          </button>
                        )}
                      </div>
                      <ul className="iaw-file-list m-0 p-0">
                        {visibleFiles.map((f) => (
                          <li key={f.path} className="iaw-file-row">
                            <span className="iaw-file-status num">{f.status}</span>
                            <code className="iaw-file-path num">{f.path}</code>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {!hasInlineInspection && prUrl && (
                    <div className="iaw-notice">
                      {t("Inline diff excerpts are unavailable here. Open PR #{pr} on GitHub to inspect files and checks.").replace("{pr}", String(parsedPr.number))}
                    </div>
                  )}
                </div>
              )}
            </section>

            {(countedVerdicts.length > 0 || checkProofs.length > 0) && (
              <section className="iaw-card" aria-label={t("Verification & reviews")}>
                <div className="iaw-card-head">
                  <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
                    {t("Verification & reviews")}
                  </h2>
                  <span className="text-micro text-ink-400">{t("Expand any row for evidence")}</span>
                </div>

                <div className="iaw-acc-list">
                  {countedVerdicts.map((v, idx) => {
                    const rowId = v.note_id ?? `${v.kind ?? "rev"}-${idx}`;
                    const open = expandedReviews.has(rowId);
                    const preview = plainMarkdownExcerpt(v.summary);
                    return (
                      <div key={rowId} className="iaw-acc-item">
                        <button
                          type="button"
                          className="iaw-acc-trigger"
                          aria-expanded={open}
                          onClick={() => toggleReviewRow(rowId)}
                        >
                          <div className="iaw-acc-left">
                            <span className="iaw-status-dot iaw-status-ok" aria-hidden="true">✓</span>
                            <div className="min-w-0">
                              <div className="text-secondary font-semibold text-ink-100">
                                {formatReviewKind(v.kind, t)}
                              </div>
                              {preview && (
                                <div className="text-label text-ink-400 iaw-acc-preview">
                                  {preview}
                                </div>
                              )}
                            </div>
                          </div>
                          <div className="iaw-acc-right">
                            <span className="iaw-pill iaw-pill-ok">{t("Pass")}</span>
                            <span className="iaw-acc-chev" aria-hidden="true">▸</span>
                          </div>
                        </button>
                        {open && (
                          <div className="iaw-acc-body">
                            {v.summary && (
                              <div className="iaw-md">
                                <Md text={v.summary} />
                              </div>
                            )}
                            {(v.github_login || v.principal || v.risk) && (
                              <div className="flex flex-wrap items-center gap-3 text-micro text-ink-400 mt-2 pt-2 border-t border-ink-850">
                                {(v.github_login || v.principal) && (
                                  <span className="num">
                                    {t("Reviewer")}: {v.github_login ?? v.principal}
                                  </span>
                                )}
                                {v.risk && (
                                  <span className="num">
                                    {t("Risk")}: {v.risk}
                                  </span>
                                )}
                              </div>
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}

                  {checkProofs.length > 0 && (
                    <div className="iaw-acc-item">
                      <button
                        type="button"
                        className="iaw-acc-trigger"
                        aria-expanded={expandedReviews.has("__checks__")}
                        onClick={() => toggleReviewRow("__checks__")}
                      >
                        <div className="iaw-acc-left">
                          <span className="iaw-status-dot iaw-status-ok" aria-hidden="true">✓</span>
                          <div className="min-w-0">
                            <div className="text-secondary font-semibold text-ink-100">
                              {t("Automated checks")}
                            </div>
                            <div className="text-label text-ink-400 iaw-acc-preview">
                              {checkProofs.length} {t("required checks passed")}
                            </div>
                          </div>
                        </div>
                        <div className="iaw-acc-right">
                          <span className="iaw-pill iaw-pill-ok num">
                            {checkProofs.length} / {checkProofs.length}
                          </span>
                          <span className="iaw-acc-chev" aria-hidden="true">▸</span>
                        </div>
                      </button>
                      {expandedReviews.has("__checks__") && (
                        <div className="iaw-acc-body">
                          <div className="flex flex-wrap gap-1.5">
                            {checkProofs.map((c) => (
                              <SafeLink
                                key={c.context}
                                href={c.run_url}
                                className="iaw-check-chip num"
                              >
                                ✓ {c.context} ↗
                              </SafeLink>
                            ))}
                          </div>
                        </div>
                      )}
                    </div>
                  )}
                </div>
              </section>
            )}
          </div>

          <div className="iaw-rail">
            <section className="iaw-decision" aria-label={t("Owner decision")}>
              <div className="iaw-pane-head">
                <div className="min-w-0">
                  <span className="slabel">{t("Owner decision")}</span>
                  {reqExpiresText && (
                    <div className="text-micro text-ink-400 mt-0.5">
                      {t("Expires")} {reqExpiresText}
                    </div>
                  )}
                </div>
                {reqCode && <span className="pill bg-ink-800 text-accent num">{reqCode}</span>}
              </div>

              {reqSummaryText && (
                <div className="iaw-req-summary">
                  {reqState && (
                    <div className="text-micro uppercase tracking-wider font-medium text-ink-300">
                      {reqState}
                    </div>
                  )}
                  <p className="text-label text-ink-200 mt-1 mb-0">{reqSummaryText}</p>
                </div>
              )}

              <HostedGateBody
                gate={gate}
                actions={actions}
                readOnly={readOnly}
                target={managedTarget}
                compact
              />

              {canRejectRequest && (
                <div className="iaw-reject-wrap">
                  {!rejectOpen ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => setRejectOpen(true)}
                    >
                      {t("Reject request")}
                    </Button>
                  ) : (
                    <div className="grid gap-2 pt-2 border-t border-ink-800">
                      <label className="text-micro text-ink-400" htmlFor={`iaw-reject-${detail.id}`}>
                        {t("Rejection note (optional)")}
                      </label>
                      <textarea
                        id={`iaw-reject-${detail.id}`}
                        className="field text-label"
                        rows={2}
                        maxLength={500}
                        value={rejectReason}
                        onChange={(e) => setRejectReason(e.target.value)}
                        placeholder={t("Why this request is being dismissed…")}
                      />
                      {rejectError && <p className="text-micro text-fail m-0">{rejectError}</p>}
                      <div className="flex flex-wrap items-center gap-2">
                        <Button
                          variant="danger"
                          size="sm"
                          loading={rejectBusy}
                          onClick={() => void submitRejectRequest()}
                        >
                          {t("Confirm reject")}
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={rejectBusy}
                          onClick={() => {
                            setRejectOpen(false);
                            setRejectError(null);
                          }}
                        >
                          {t("Cancel")}
                        </Button>
                      </div>
                    </div>
                  )}
                </div>
              )}
            </section>

            {quietContextDisclosure}
          </div>
        </div>
      </section>
    );
  }

  // Non-code deliverable mode (proposal, quotation, marketing campaign, project milestone, design)
  const deliv = detail.deliverable ?? null;
  if (
    !deliv &&
    hosted &&
    lookupId &&
    !requestError &&
    (requestState?.inFlight || requestState?.status === "loading")
  ) {
    return (
      <section className="iaw-workbench" aria-label={t("Review & approval workbench")}>
        <ApprovalWorkbenchSkeleton />
      </section>
    );
  }
  const primaryArtifact = deliv?.artifact ?? null;
  const isImageArtifact = Boolean(primaryArtifact && IMAGE_ARTIFACT_RE.test(primaryArtifact));
  const otherArtifacts = (detail.artifacts ?? []).filter((a) => a.name !== primaryArtifact);
  const artifactCount = (primaryArtifact ? 1 : 0) + otherArtifacts.length;
  const criteriaDone = criteria.filter((c) => c.checked).length;

  const delivStage = deliv
    ? deliv.status === "approved"
      ? 2
      : deliv.status === "changes_requested"
        ? 0
        : 1
    : 1;
  const delivSteps = [t("Drafted"), t("Approve"), t("Approved"), t("Done")];

  return (
    <section className="iaw-workbench" aria-label={t("Review & approval workbench")}>
      {requestError && (
        <div className="iaw-notice iaw-notice-warn mb-3" role="status">
          {requestError}
        </div>
      )}
      {deliv ? (
        <div className="iaw-layout">
          <div className="iaw-evidence">
            <section className="iaw-card" aria-label={t("Outcome and impact")}>
              <div className="iaw-card-head">
                <span className="slabel">
                  {t("Deliverable")} · v{deliv.version}
                </span>
                {primaryArtifact && (
                  <SafeLink href={api.artifactUrl(detail.id, primaryArtifact)} className="lnk num text-label shrink-0">
                    {t("Open artifact")} ↗
                  </SafeLink>
                )}
              </div>

              <div className="iaw-impact-strip">
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Version")}</div>
                  <div className="iaw-impact-v num">v{deliv.version}</div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Status")}</div>
                  <div className="iaw-impact-v">{formatDeliverableStatus(deliv.status, t)}</div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Submitted by")}</div>
                  <div className="iaw-impact-v">
                    {formatTicketOwner(deliv.submitted_by) ?? deliv.submitted_by}
                  </div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Attachments")}</div>
                  <div className="iaw-impact-v num">
                    {artifactCount} {t(artifactCount === 1 ? "file" : "files")} · {delivRefs.length} {t(delivRefs.length === 1 ? "link" : "links")}
                  </div>
                </div>
              </div>
            </section>

            <section className="iaw-card" aria-label={t("Deliverable preview")}>
              <div className="iaw-sections">
                <div className="iaw-block">
                  <div className="iaw-block-label">{t("Deliverable summary")}</div>
                  <div className="iaw-md">
                    <Md text={deliv.summary} />
                  </div>
                </div>

                {primaryArtifact && isImageArtifact && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Preview")}</div>
                    <img
                      src={api.artifactUrl(detail.id, primaryArtifact)}
                      alt={primaryArtifact}
                      className="iaw-artifact-img"
                    />
                  </div>
                )}

                {(primaryArtifact || otherArtifacts.length > 0) && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Attached artifacts")}</div>
                    <ul className="iaw-file-list m-0 p-0">
                      {primaryArtifact && (
                        <li className="iaw-file-row">
                          <span className="iaw-file-status num">v{deliv.version}</span>
                          <SafeLink href={api.artifactUrl(detail.id, primaryArtifact)} className="lnk num iaw-file-path">
                            {primaryArtifact}
                          </SafeLink>
                        </li>
                      )}
                      {otherArtifacts.map((a) => (
                        <li key={a.name} className="iaw-file-row">
                          <span className="iaw-file-status num">{Math.max(1, Math.round(a.size / 1024))}k</span>
                          <SafeLink href={api.artifactUrl(detail.id, a.name)} className="lnk num iaw-file-path">
                            {a.name}
                          </SafeLink>
                        </li>
                      ))}
                    </ul>
                  </div>
                )}

                {delivRefs.length > 0 && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Linked previews & notes")}</div>
                    <ul className="iaw-file-list m-0 p-0">
                      {delivRefs.map((ref, idx) => (
                        <li key={`deliv-ref-${idx}`} className="iaw-file-row">
                          <span className="iaw-file-status num">{ref.kind}</span>
                          {ref.url ? (
                            <SafeLink href={ref.url} className="lnk iaw-file-path">
                              {ref.label ?? ref.url} ↗
                            </SafeLink>
                          ) : (
                            <span className="iaw-file-path num">{ref.label ?? ref.path}</span>
                          )}
                        </li>
                      ))}
                    </ul>
                  </div>
                )}
              </div>
            </section>

            {criteria.length > 0 && (
              <section className="iaw-card" aria-label={t("Acceptance criteria")}>
                <div className="iaw-card-head">
                  <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
                    {t("Acceptance criteria")}
                  </h2>
                  <span className="iaw-pill iaw-pill-ok num">
                    {criteriaDone} / {criteria.length}
                  </span>
                </div>
                <ul className="iaw-file-list m-0 p-0">
                  {criteria.map((item, idx) => (
                    <li key={`crit-${idx}`} className="iaw-file-row">
                      <span className={`iaw-file-status num ${item.checked ? "text-ok" : "text-ink-400"}`}>
                        {item.checked ? "✓" : "○"}
                      </span>
                      <span className="iaw-file-path">{item.text}</span>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </div>

          <div className="iaw-rail">
            <section className="iaw-decision" aria-label={t("Owner decision")}>
              <div className="iaw-pane-head">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="slabel">{t("Owner decision")}</span>
                  <span
                    className={`iaw-pill ${deliv.status === "approved" ? "iaw-pill-ok" : deliv.status === "changes_requested" ? "iaw-pill-warn" : "iaw-pill-accent"}`}
                  >
                    {formatDeliverableStatus(deliv.status, t)}
                  </span>
                </div>
                {reqCode && <span className="pill bg-ink-800 text-accent num">{reqCode}</span>}
              </div>

              <ol className="rv-gate-stepper mb-3" aria-label={t("Deliverable progress")}>
                {delivSteps.map((label, idx) => {
                  const done = idx < delivStage;
                  const current = idx === delivStage;
                  const stepState = done ? "done" : current ? "current" : "pending";
                  return (
                    <li
                      key={label}
                      className="rv-gate-step"
                      data-stage-state={stepState}
                      aria-current={current ? "step" : undefined}
                    >
                      <span className="rv-gate-step-dot" aria-hidden="true">
                        {done ? "✓" : idx + 1}
                      </span>
                      <span className="rv-gate-step-label">{label}</span>
                    </li>
                  );
                })}
              </ol>

              <DeliverableCard
                issue={detail}
                readOnly={readOnly}
                embedded
                onUpdated={(resp) => onUpdated(resp, `${detail.id} deliverable`)}
              />
            </section>

            {quietContextDisclosure}
          </div>
        </div>
      ) : quietContextDisclosure ? (
        quietContextDisclosure
      ) : null}
    </section>
  );
}
