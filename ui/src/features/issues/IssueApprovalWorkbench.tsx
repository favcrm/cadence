import { useCallback, useEffect, useMemo, useState } from "react";
import { api, ApiError, type HostedApprovalRequest, type WriteResp } from "../../lib/api";
import { useTranslate } from "../../lib/localeText";
import type { IssueDetail, PendingApprovalSummary } from "../../lib/types";
import { Button } from "../../ui/Button";
import Md from "../../ui/Md";
import SafeLink from "../../ui/SafeLink";
import { prTarget } from "../home/ApproveHead";
import { HostedGateBody, useHostedGateActions, useHostedMergeGate } from "../home/HostedMergeGate";
import DeliverableCard from "./DeliverableCard";
import { ApprovalWorkbenchSkeleton } from "./IssueSkeleton";
import { dedupRefs, prRef } from "./model";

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

function approvalErrorMessage(err: unknown, t: (key: string) => string): string {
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
}: {
  detail: IssueDetail;
  approvalId?: string | null;
  hosted: boolean;
  readOnly: boolean;
  onUpdated: (resp: WriteResp, verb: string) => void;
  onRefresh: () => void;
}) {
  const t = useTranslate();
  const normalizedApprovalId = approvalId?.trim() || null;
  const [request, setRequest] = useState<HostedApprovalRequest | null>(null);
  const [requestLoading, setRequestLoading] = useState(false);
  const [requestError, setRequestError] = useState<string | null>(null);
  const [showAllFiles, setShowAllFiles] = useState(false);
  const [rejectOpen, setRejectOpen] = useState(false);
  const [rejectReason, setRejectReason] = useState("");
  const [rejectBusy, setRejectBusy] = useState(false);
  const [rejectError, setRejectError] = useState<string | null>(null);

  const lookupId = normalizedApprovalId ?? detail.pending_approval?.id ?? null;

  useEffect(() => {
    setShowAllFiles(false);
    setRejectOpen(false);
    setRejectReason("");
    setRejectError(null);
  }, [detail.id, normalizedApprovalId]);

  const loadRequest = useCallback(
    async (id: string, signal?: AbortSignal) => {
      setRequestLoading(true);
      setRequestError(null);
      try {
        const res = await api.approvalRequest(id, signal);
        if (!signal?.aborted) {
          setRequest(res.request);
          setRequestLoading(false);
        }
      } catch (err) {
        if (signal?.aborted) return;
        setRequest(null);
        setRequestLoading(false);
        setRequestError(normalizedApprovalId ? approvalErrorMessage(err, t) : null);
      }
    },
    [normalizedApprovalId, t],
  );

  useEffect(() => {
    if (!hosted || !lookupId) {
      setRequest(null);
      setRequestLoading(false);
      setRequestError(null);
      return;
    }
    const ac = new AbortController();
    void loadRequest(lookupId, ac.signal);
    return () => ac.abort();
  }, [hosted, lookupId, loadRequest]);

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
      if (lookupId && hosted) void loadRequest(lookupId);
      if (gate.card?.issue !== detail.id) onRefresh();
    },
    target: managedTarget,
    onChange: () => {
      if (lookupId && hosted) void loadRequest(lookupId);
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
      setRequest(res.request);
      setRejectOpen(false);
      setRejectReason("");
      onRefresh();
    } catch (err) {
      setRejectError(err instanceof Error ? err.message : t("Could not reject approval request."));
    } finally {
      setRejectBusy(false);
    }
  }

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
  const reqSummaryText = request?.summary ?? activeSummary?.summary ?? null;
  const reqExpiresText = formatEpochSeconds(request?.expires_at ?? activeSummary?.expires_at);
  const canRejectRequest = !readOnly && reqState === "pending" && Boolean(request?.id ?? activeSummary?.id);

  const delivRefs = useMemo(
    () => dedupRefs(detail.refs).filter((r) => r.kind === "url" || r.kind === "note"),
    [detail.refs],
  );

  if (codeMode && parsedPr) {
    return (
      <section className="iaw-workbench" aria-label={t("Review & approval workbench")}>
        <div className="iaw-stack">
          <div className="iaw-inspector">
            <div className="iaw-pane-head">
              <div className="min-w-0 flex flex-wrap items-center gap-2">
                <span className="iaw-step-num num" aria-hidden="true">1</span>
                <span className="kicker">{t("Step 1 · Inspect real result")}</span>
                {gate.card?.details.delivery_class && (
                  <span className="pill bg-ink-800 text-ink-300">
                    {gate.card.details.delivery_class}
                  </span>
                )}
              </div>
              {prUrl && (
                <SafeLink href={prUrl} className="lnk num text-label shrink-0">
                  PR #{parsedPr.number} ↗
                </SafeLink>
              )}
            </div>

            {requestError && (
              <div className="iaw-notice iaw-notice-warn" role="status">
                {requestError}
              </div>
            )}

            <div className="iaw-pr-banner">
              <div className="text-cardtitle font-medium text-ink-100">
                {gate.card?.title ?? `${parsedPr.repo}#${parsedPr.number}`}
              </div>
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-micro text-ink-400 mt-1">
                <span className="num">{parsedPr.repo}</span>
                {targetHead && (
                  <span className="num" title={targetHead}>
                    {t("Head")} {targetHead.slice(0, 7)}
                  </span>
                )}
                {gate.card?.details.changed_lines !== undefined &&
                  gate.card.details.changed_lines !== null && (
                    <span className="num">
                      {gate.card.details.changed_lines} {t("lines changed")}
                    </span>
                  )}
              </div>
            </div>

            {gate.loading && !gate.card ? (
              <ApprovalWorkbenchSkeleton embedded />
            ) : (
              <div className="iaw-sections">
                {prBodyExcerpt && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("PR summary")}</div>
                    <div className="iaw-md">
                      <Md text={prBodyExcerpt} />
                    </div>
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

                {browserQaExcerpt && (
                  <div className="iaw-block">
                    <div className="flex flex-wrap items-center justify-between gap-2 mb-1.5">
                      <span className="iaw-block-label m-0">
                        {t("Browser QA")}
                        {browserQaExcerpt.author ? ` · ${browserQaExcerpt.author}` : ""}
                      </span>
                      {browserQaExcerpt.url && (
                        <SafeLink href={browserQaExcerpt.url} className="lnk text-micro">
                          {t("View QA comment")} ↗
                        </SafeLink>
                      )}
                    </div>
                    <div className="iaw-md">
                      <Md text={browserQaExcerpt.body} />
                    </div>
                  </div>
                )}

                {countedVerdicts.length > 0 && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Independent reviews")}</div>
                    <ul className="iaw-verdict-list m-0 p-0">
                      {countedVerdicts.map((v, idx) => (
                        <li key={v.note_id ?? `${v.kind ?? "rev"}-${idx}`} className="iaw-verdict-item">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-label font-medium text-ink-100">
                              {v.kind ?? t("review")}
                            </span>
                            {v.risk && (
                              <span className="pill bg-ink-800 text-ink-300 num">
                                {t("Risk")}: {v.risk}
                              </span>
                            )}
                            {(v.github_login || v.principal) && (
                              <span className="text-micro text-ink-400 num">
                                {v.github_login ?? v.principal}
                              </span>
                            )}
                          </div>
                          {v.summary && (
                            <p className="text-label text-ink-300 mt-1 mb-0 whitespace-pre-wrap break-words">
                              {v.summary}
                            </p>
                          )}
                        </li>
                      ))}
                    </ul>
                  </div>
                )}

                {checkProofs.length > 0 && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Checks")}</div>
                    <div className="flex flex-wrap gap-1.5">
                      {checkProofs.map((c) => (
                        <SafeLink
                          key={c.context}
                          href={c.run_url}
                          className="pill text-ok bg-ink-800"
                        >
                          {c.context} ↗
                        </SafeLink>
                      ))}
                    </div>
                  </div>
                )}

                {!hasInlineInspection && prUrl && (
                  <div className="iaw-notice">
                    {t("Inline diff excerpts are unavailable here. Open PR #{pr} on GitHub to inspect files and checks.").replace("{pr}", String(parsedPr.number))}
                  </div>
                )}
              </div>
            )}
          </div>

          <section className="iaw-decision" aria-label={t("Owner decision")}>
            <div className="iaw-pane-head">
              <div className="flex flex-wrap items-center gap-2">
                <span className="iaw-step-num iaw-step-num-action num" aria-hidden="true">2</span>
                <span className="kicker">{t("Step 2 · Owner decision")}</span>
              </div>
              {reqCode && <span className="pill bg-ink-800 text-accent num">{reqCode}</span>}
            </div>

            {reqSummaryText && (
              <div className="iaw-req-summary">
                <div className="flex flex-wrap items-center gap-2 text-micro text-ink-400">
                  {reqState && <span className="uppercase tracking-wider font-medium text-ink-200">{reqState}</span>}
                  {reqExpiresText && <span>{t("Expires")} {reqExpiresText}</span>}
                </div>
                <p className="text-label text-ink-200 mt-1 mb-0">{reqSummaryText}</p>
              </div>
            )}

            <HostedGateBody
              gate={gate}
              actions={actions}
              readOnly={readOnly}
              target={managedTarget}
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
        </div>
      </section>
    );
  }

  // Non-code deliverable mode (design, proposal, report, document) or unavailable ?approval= fallback
  const deliv = detail.deliverable ?? null;
  const primaryArtifact = deliv?.artifact ?? null;
  const isImageArtifact = Boolean(primaryArtifact && IMAGE_ARTIFACT_RE.test(primaryArtifact));
  const otherArtifacts = (detail.artifacts ?? []).filter((a) => a.name !== primaryArtifact);

  return (
    <section className="iaw-workbench" aria-label={t("Review & approval workbench")}>
      {requestError && (
        <div className="iaw-notice iaw-notice-warn mb-3" role="status">
          {requestError}
          {requestLoading ? "" : ""}
        </div>
      )}
      {deliv ? (
        <div className="iaw-stack">
          <div className="iaw-inspector">
            <div className="iaw-pane-head">
              <div className="flex flex-wrap items-center gap-2">
                <span className="iaw-step-num num" aria-hidden="true">1</span>
                <span className="kicker">{t("Step 1 · Inspect real result")}</span>
                <span className="pill bg-ink-800 text-ink-300 num">v{deliv.version}</span>
                <span
                  className={`pill ${deliv.status === "approved" ? "text-ok bg-ink-800" : "text-accent bg-ink-800"}`}
                >
                  {deliv.status.replace("_", " ")}
                </span>
              </div>
              {primaryArtifact && (
                <SafeLink href={api.artifactUrl(detail.id, primaryArtifact)} className="lnk num text-label">
                  {t("Open artifact")} ↗
                </SafeLink>
              )}
            </div>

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
          </div>

          <section className="iaw-decision" aria-label={t("Owner decision")}>
            <div className="iaw-pane-head">
              <div className="flex flex-wrap items-center gap-2">
                <span className="iaw-step-num iaw-step-num-action num" aria-hidden="true">2</span>
                <span className="kicker">{t("Step 2 · Owner decision")}</span>
              </div>
            </div>
            <DeliverableCard
              issue={detail}
              readOnly={readOnly}
              onUpdated={(resp) => onUpdated(resp, `${detail.id} deliverable`)}
            />
          </section>
        </div>
      ) : null}
    </section>
  );
}
