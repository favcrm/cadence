import { useEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import type { ApproveCardState, ApproveCardView } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { isApproveCardView } from "../../lib/hostedGate";
import type { IssueDetail } from "../../lib/types";
import Button from "../../ui/Button";
import SafeLink from "../../ui/SafeLink";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { isolate } from "../decisions/stagedWrite";
import { READ_ONLY_COPY } from "./AnswerForm";
import { prTarget } from "./ApproveHead";
import {
  managedPhase,
  matchesTarget,
  primaryMergeLabel,
  useHostedMergeGate,
  type HostedMergeGateState,
  type ManagedTarget,
} from "./hostedMergeGateModel";
import { changeSize, type HomeNeed } from "./needs";
import { useHostedGateActions, type HostedGateActions } from "./useHostedGateActions";

export { isApproveCardView };
export type { HostedMergeGateState } from "./hostedMergeGateModel";
export { useHostedMergeGate } from "./hostedMergeGateModel";
export type { HostedGateActions } from "./useHostedGateActions";
export { useHostedGateActions } from "./useHostedGateActions";

const STAGE_STEPS = [
  { key: "checks", label: "Checks" },
  { key: "approved", label: "Approved" },
  { key: "in_queue", label: "In queue" },
  { key: "merged", label: "Merged" },
] as const;

const STATE_BADGES: Record<ApproveCardState, { label: string; tone: "ok" | "warn" | "fail" | "accent" }> = {
  ready: { label: "Ready to merge", tone: "ok" },
  needs_1: { label: "Needs 1 approval", tone: "warn" },
  needs_n: { label: "Needs approvals", tone: "warn" },
  merging: { label: "In merge queue", tone: "accent" },
  merged: { label: "Merged", tone: "ok" },
  head_moved: { label: "Updated PR commit", tone: "warn" },
  ejected: { label: "Removed from queue", tone: "fail" },
  unavailable: { label: "Unavailable", tone: "fail" },
};

const CHECKLIST_GLYPH: Record<"pass" | "fail" | "pending" | "info", string> = {
  pass: "✓",
  fail: "✕",
  pending: "○",
  info: "·",
};

const MANAGED_PHASE_LABELS: Record<string, string> = {
  not_started: "Not started", reviewing: "Reviews in progress", changes_requested: "Changes requested",
  waiting_for_gate: "Waiting for merge checks", ready_for_approval: "Ready for approval",
  ready_to_queue: "Ready to queue", merge_requested: "Merge requested", queued: "Queued",
  queue_unconfirmed: "Queue status unconfirmed", queue_unavailable: "GitHub queue unavailable",
  merged: "Merged", unavailable: "Unavailable",
};
const MANAGED_SLOT_LABELS: Record<string, string> = {
  waiting: "Waiting", queued: "Queued", running: "Running", pass: "Passed",
  revise: "Changes requested", blocked: "Blocked",
};

function GateDetails({ card }: { card: ApproveCardView }) {
  const t = useTranslate();
  const [shown, setShown] = useState(false);
  const { details } = card;
  return (
    <div className="rv-gate-details">
      <button type="button" className="rv-dlnk" aria-expanded={shown} onClick={() => setShown((s) => !s)}>
        {t("Details")}
      </button>
      {shown && (
        <div className="rv-gate-techwrap">
          <pre className="rv-tech">
            {[
              `${card.repo}#${card.pr}`,
              details.head_sha ? `head ${details.head_sha}` : null,
              details.base_ref ? `base ${details.base_ref}${details.base_sha ? ` (${details.base_sha.slice(0, 12)})` : ""}` : null,
              details.delivery_class ? `class ${details.delivery_class}` : null,
              details.policy_digest ? `policy ${details.policy_digest}` : null,
              details.approval_id ? `approval ${details.approval_id}` : null,
              details.evidence_id ? `evidence ${details.evidence_id}` : null,
              details.approval_kind ? `mode ${details.approval_kind}` : null,
            ]
              .filter(Boolean)
              .join("\n")}
          </pre>
          {details.check_proofs.length > 0 && (
            <>
              <h5 className="rv-h">{t("Signed workflow proofs")}</h5>
              <ul className="rv-gate-proofs">
                {details.check_proofs.map((proof, i) => (
                  <li key={`${proof.context}:${i}`}>
                    <SafeLink className="lnk" href={proof.run_url}>
                      {proof.context}
                    </SafeLink>
                    <span className="num">{proof.workflow_path}</span>
                  </li>
                ))}
              </ul>
            </>
          )}
          {details.counted_verdicts.length > 0 && (
            <>
              <h5 className="rv-h">{t("Counted reviews")}</h5>
              <ul className="rv-verdicts">
                {details.counted_verdicts.map((v, i) => (
                  <li key={`${v.principal ?? v.github_login ?? "r"}:${i}`}>
                    <span>
                      <bdi>{isolate(v.github_login || v.principal || "reviewer")}</bdi> ·{" "}
                      <bdi>{isolate(`${v.kind ?? "review"}: ${v.outcome ?? "recorded"}`)}</bdi>
                    </span>
                    {v.head_sha && <small>{v.head_sha.slice(0, 12)}</small>}
                  </li>
                ))}
              </ul>
            </>
          )}
        </div>
      )}
    </div>
  );
}

function ReasonPrompt({
  label,
  placeholder,
  busy,
  onSend,
}: {
  label: string;
  placeholder: string;
  busy: boolean;
  onSend: (reason: string) => void;
}) {
  const t = useTranslate();
  const [reason, setReason] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  return (
    <div className="rv-sendback">
      <textarea
        value={reason}
        onChange={(e) => {
          setReason(e.target.value);
          if (localError) setLocalError(null);
        }}
        onFocus={(e) => e.currentTarget.scrollIntoView?.({ block: "center" })}
        rows={3}
        placeholder={t(placeholder)}
        aria-label={t(placeholder)}
      />
      {localError && (
        <p className="rv-error m-0" role="alert">
          {localError}
        </p>
      )}
      <Button
        size="sm"
        loading={busy}
        disabled={busy}
        onClick={() => {
          const trimmed = reason.trim();
          if (!trimmed) {
            setLocalError(t("Please enter a brief reason."));
            return;
          }
          onSend(trimmed);
        }}
      >
        {t(label)}
      </Button>
    </div>
  );
}

export function HostedGateBody({
  gate,
  actions,
  readOnly,
  lead,
  whatChanges,
  target,
  managedOnly = false,
  showActions = true,
  compact = false,
}: {
  gate: HostedMergeGateState;
  actions: HostedGateActions;
  readOnly: boolean;
  lead?: string | null;
  whatChanges?: string | null;
  showActions?: boolean;
  target?: ManagedTarget;
  managedOnly?: boolean;
  compact?: boolean;
}) {
  const t = useTranslate();
  const card = gate.card;
  const [confirmAction, setConfirmAction] = useState<"reviews" | "merge" | null>(null);
  const targetMatches = Boolean(card && target && !gate.loading && !gate.loadError && matchesTarget(card, target));
  const managed = managedOnly || card?.managed_review !== undefined;
  const phase = card ? managedPhase(card) : null;
  // The legacy send-back route is ticket-scoped, not pinned to a reviewed head.
  const canSendBack = !managed && !readOnly && card?.can_send_back;
  useEffect(() => setConfirmAction(null), [target?.project, target?.issue, target?.repo, target?.pr, target?.head, phase]);

  if (gate.loading && !card && !gate.memberRestricted && !gate.loadError) {
    return <p className="rv-note">{t("Checking hosted merge gate…")}</p>;
  }

  if (gate.memberRestricted) {
    return (
      <div className="rv-gate" data-gate-state="member-restricted">
        <p className="rv-note">{t("Only the board's owner can approve or publish.")}</p>
      </div>
    );
  }

  if (!card) {
    return (
      <div className="rv-gate" data-gate-state="load-error">
        {actions.notice && <p className="rv-note" role="status">{actions.notice}</p>}
        {actions.error && <p className="rv-error" role="alert">{actions.error}</p>}
        {gate.loadError && <p className="rv-error" role="alert">{gate.loadError}</p>}
        <Button size="sm" onClick={() => void gate.refresh()}>{t("Refresh gate")}</Button>
      </div>
    );
  }

  const canStopMerge = !managed && !readOnly && card.can_revoke && card.details.approval_id;
  // GitHub's stop operation is PR-scoped, not conditional on the reviewed commit.
  const manageMergeHref = managed && !readOnly &&
    (card.can_revoke || phase === "queued" || phase === "merge_requested") ? card.pr_url : null;

  const badge = managed
    ? { label: MANAGED_PHASE_LABELS[phase ?? ""] ?? "Unavailable", tone: "accent" }
    : STATE_BADGES[card.state];
  const rawStageIdx = managed
    ? phase === "merged" ? 3 : phase === "queued" ? 2 : -1
    : card.progress_stage ? STAGE_STEPS.findIndex((step) => step.key === card.progress_stage) : -1;
  // When checks are already green and the PR is ready for owner approval,
  // Checks is done (✓) and Approved is the active step.
  const stageIdx =
    !managed && card.state === "ready" && card.progress_stage === "checks"
      ? 1
      : rawStageIdx;
  const readyForDecision = !managed && card.state === "ready" && card.can_approve_and_merge;
  const hasAuthorQaNotice =
    readyForDecision && card.details.reasons.some((reason) => reason.includes("author_self_review"));

  return (
    <div
      className="rv-gate"
      data-gate-state={card.state}
      data-managed={managed || undefined}
      data-compact={compact ? "true" : undefined}
    >
      <div className="rv-gate-head">
        <span className={`rv-gate-pill rv-gate-pill-${badge.tone}`} role="status">
          {t(badge.label)}
        </span>
        {!compact && (
          card.pr_url ? (
            <SafeLink className="lnk rv-gate-prlink num" href={card.pr_url}>
              {`${card.repo}#${card.pr}`}
            </SafeLink>
          ) : (
            <span className="num rv-gate-prlink">{`${card.repo}#${card.pr}`}</span>
          )
        )}
      </div>
      {managed && (
        <div className="rv-gate-managed">
          <h4 className="rv-h">{t("Managed reviews")}</h4>
          {Array.isArray(card.managed_review?.slots) && (
            <ul className="rv-gate-checklist">
              {card.managed_review.slots.filter((slot) => slot && typeof slot.key === "string" && typeof slot.label === "string" && typeof slot.status === "string").map((slot) => (
                <li key={slot.key} className="rv-gate-check">
                  <span><bdi>{isolate(slot.label)}</bdi>: {t(MANAGED_SLOT_LABELS[slot.status] ?? "Unavailable")}</span>
                  {typeof slot.at === "number" && Number.isFinite(slot.at) && !Number.isNaN(new Date(slot.at).getTime()) && <time dateTime={new Date(slot.at).toISOString()}>{new Date(slot.at).toLocaleString()}</time>}
                </li>
              ))}
            </ul>
          )}
          {target && !matchesTarget(card, target) && <p className="rv-error" role="alert">{t("The selected pull request head changed. Reopen this item to review the current head.")}</p>}
          {gate.loadError && <p className="rv-error" role="alert">{gate.loadError}</p>}
        </div>
      )}

      {!managed && !compact && <p className="rv-gate-headline"><bdi>{isolate(card.headline)}</bdi></p>}

      {(!managed || stageIdx >= 0) && <ol className="rv-gate-stepper" aria-label={t("Merge gate progress")}>
        {STAGE_STEPS.map((step, idx) => {
          const done = stageIdx === STAGE_STEPS.length - 1 ? true : idx < stageIdx;
          const current = stageIdx >= 0 && stageIdx < STAGE_STEPS.length - 1 && idx === stageIdx;
          const stepState = done ? "done" : current ? "current" : "pending";
          return (
            <li
              key={step.key}
              className="rv-gate-step"
              data-stage-state={stepState}
              aria-current={current ? "step" : undefined}
            >
              <span className="rv-gate-step-dot" aria-hidden="true">
                {done ? "✓" : idx + 1}
              </span>
              <span className="rv-gate-step-label">{t(step.label)}</span>
            </li>
          );
        })}
      </ol>}

      {lead && <p className="rv-lead">{lead}</p>}

      {whatChanges && (
        <>
          <h4 className="rv-h">{t("What changes")}</h4>
          <p className="rv-note">{whatChanges}</p>
        </>
      )}

      {card.checklist.length > 0 && (
        <>
          <h4 className="rv-h">{t("Merge checks")}</h4>
          <ul className="rv-gate-checklist">
            {card.checklist.map((item) => (
              <li key={item.id} className="rv-gate-check" data-check-status={item.status}>
                <span className="rv-gate-check-icon" aria-hidden="true">
                  {CHECKLIST_GLYPH[item.status]}
                </span>
                <div className="rv-gate-check-body">
                  <div className="rv-gate-check-label"><bdi>{isolate(item.label)}</bdi></div>
                  {item.summary && <div className="rv-gate-check-summary"><bdi>{isolate(item.summary)}</bdi></div>}
                </div>
              </li>
            ))}
          </ul>
        </>
      )}

      {hasAuthorQaNotice && (
        <div className="rv-gate-ready-note" role="status">
          {t("Approving also accepts the author's Browser QA report for this head.")}
        </div>
      )}

      {card.details.reasons.length > 0 && (
        <details className="rv-gate-techwrap" open={readyForDecision ? undefined : !managed || undefined}>
          <summary className="rv-h">
            {readyForDecision ? t("Technical gate notes") : t("Refusal reasons")}
          </summary>
          <ul className="rv-gate-reasons">
            {card.details.reasons.map((reason, i) => (
              <li key={`${i}:${reason}`}>
                <bdi>{isolate(reason)}</bdi>
              </li>
            ))}
          </ul>
        </details>
      )}

      {actions.otpPromptOpen && (!managed || confirmAction === "merge") && (
        <div className="rv-gate-otp" aria-label={t("Email verification")}>
          <h4 className="rv-h mt-0">{t("Email verification")}</h4>
          {!actions.challenge ? (
            <p className="rv-note m-0">
              {t("Verify with a 6-digit email code before approving and queuing this merge.")}
            </p>
          ) : (
            <>
              <p className="rv-note m-0">
                {actions.challenge.email_hint
                  ? `${t("Verification code sent to")} ${actions.challenge.email_hint}`
                  : t("Verification code sent to your owner email.")}
              </p>
              <div className="rv-gate-otp-row">
                <input
                  type="text"
                  inputMode="numeric"
                  autoComplete="one-time-code"
                  maxLength={6}
                  pattern="[0-9]{6}"
                  className="field rv-gate-otp-input num"
                  aria-label={t("6-digit verification code")}
                  placeholder="000000"
                  disabled={actions.busy !== null || readOnly}
                  value={actions.otpCode}
                  onChange={(e) => actions.setOtpCode(e.target.value)}
                  onKeyDown={(e) => {
                    if (
                      e.key === "Enter" &&
                      actions.otpCode.length === 6 &&
                      actions.busy === null &&
                      !readOnly
                    ) {
                      e.preventDefault();
                      void actions.verifyAndMerge();
                    }
                  }}
                />
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={actions.busy !== null || readOnly}
                  onClick={() => void actions.sendCode()}
                >
                  {t("Resend code")}
                </Button>
              </div>
            </>
          )}
        </div>
      )}

      {canStopMerge && (
        <div className="rv-gate-inline-action">
          <Button
            size="sm"
            disabled={actions.busy !== null}
            onClick={() => actions.setRevokeOpen((open) => !open)}
          >
            {t("Stop merge")}
          </Button>
          {actions.revokeOpen && (
            <ReasonPrompt
              label="Confirm stop merge"
              placeholder="Why are you stopping this merge?"
              busy={actions.busy === "revoke"}
              onSend={(reason) => void actions.revoke(reason)}
            />
          )}
        </div>
      )}
      {manageMergeHref && (
        <div className="rv-gate-inline-action">
          <SafeLink className="lnk" href={manageMergeHref}>{t("Manage merge on GitHub")}</SafeLink>
        </div>
      )}

      {showActions && (
        <div className="rv-gate-inline-actions">
          {managed && targetMatches && !readOnly && phase === "not_started" && (
            confirmAction === "reviews" ? (
              <>
                <p className="rv-note rv-gate-confirm">{t("Start configured reviews for this exact head?")} <code>{target?.head}</code></p>
                <Button size="sm" variant="primary" disabled={actions.busy !== null} loading={actions.busy === "reviews"} onClick={() => void actions.startReviews()}>{t("Confirm start reviews")}</Button>
                <Button size="sm" disabled={actions.busy !== null} onClick={() => setConfirmAction(null)}>{t("Cancel")}</Button>
              </>
            ) : <Button size="sm" variant="primary" disabled={actions.busy !== null} onClick={() => setConfirmAction("reviews")}>{t("Start managed reviews")}</Button>
          )}
          {managed && targetMatches && !readOnly && (phase === "ready_to_queue" || phase === "ready_for_approval") && (
            confirmAction === "merge" ? (
              <>
                <p className="rv-note rv-gate-confirm">{t("Confirm this action for the exact head:")} <code>{target?.head}</code></p>
                <Button size="sm" variant="primary" loading={actions.busy === "merge" || actions.busy === "verify_merge" || actions.busy === "send_code"} disabled={actions.busy !== null || (actions.otpPromptOpen && Boolean(actions.challenge) && actions.otpCode.length !== 6)} onClick={() => void (actions.otpPromptOpen ? actions.verifyAndMerge() : actions.mergeWithFreshSession())}>
                  {actions.otpPromptOpen ? (actions.challenge ? t("Verify & queue") : t("Send 6-digit code")) : t("Confirm merge request")}
                </Button>
                <Button size="sm" disabled={actions.busy !== null} onClick={() => setConfirmAction(null)}>{t("Cancel")}</Button>
              </>
            ) : <Button size="sm" variant="primary" disabled={actions.busy !== null} onClick={() => setConfirmAction("merge")}>{t(phase === "ready_to_queue" ? "Queue merge" : "Approve & queue")}</Button>
          )}
          {!managed && card.can_approve_and_merge && !readOnly && (
            <Button
              variant="primary"
              size="sm"
              className={compact ? "rv-gate-primary-btn" : undefined}
              loading={actions.busy === "merge" || actions.busy === "verify_merge" || actions.busy === "send_code"}
              disabled={
                actions.busy !== null ||
                (actions.otpPromptOpen && Boolean(actions.challenge) && actions.otpCode.length !== 6)
              }
              onClick={() =>
                void (actions.otpPromptOpen
                  ? actions.verifyAndMerge()
                  : actions.mergeWithFreshSession())
              }
            >
              {primaryMergeLabel(actions.otpPromptOpen, Boolean(actions.challenge), t)}
            </Button>
          )}
          {canSendBack && (
            <Button
              size="sm"
              disabled={actions.busy !== null}
              onClick={() => actions.setSendBackOpen((open) => !open)}
            >
              {t("Send back…")}
            </Button>
          )}
          <Button size="sm" variant="ghost" onClick={() => void gate.refresh()}>
            {t("Refresh gate")}
          </Button>
        </div>
      )}

      {canSendBack && actions.sendBackOpen && (
        <ReasonPrompt
          label="Send back"
          placeholder="What should change before this goes out?"
          busy={actions.busy === "send_back"}
          onSend={(reason) => void actions.sendBack(reason)}
        />
      )}

      {actions.notice && (
        <p className="rv-note" role="status">
          {actions.notice}
        </p>
      )}
      {actions.error && (
        <p className="rv-error" role="alert">
          {actions.error}
        </p>
      )}

      <GateDetails card={card} />
    </div>
  );
}

/**
 * Drawer panel replacing `MergeReview` when `GET /api/approvals/gate` is served
 * by a hosted board. Receives DecisionPanel's layout helpers via props so both
 * panels share the exact drawer shell and footer semantics.
 */
export function HostedMergeGate({
  need,
  gate,
  lead,
  block,
  index,
  total,
  onDone,
  onClose,
  onAsk,
  Shell,
  Foot,
  waiting,
}: {
  need: HomeNeed;
  gate: HostedMergeGateState;
  lead?: string | null;
  block: string | null;
  index: number;
  total: number;
  onDone: (key: string, text: string) => void;
  onClose: () => void;
  onAsk: (need: HomeNeed, lead: string) => void;
  Shell: (props: {
    need: HomeNeed;
    verb: string;
    title: string;
    subtitle: string;
    body: ReactNode;
    foot: ReactNode;
  }) => ReactElement;
  Foot: (props: {
    primary: ReactNode;
    secondary: ReactNode;
    block: string | null;
    index: number;
    total: number;
    onClose: () => void;
  }) => ReactElement;
  waiting: (need: HomeNeed, t: (s: string) => string) => string;
}) {
  const t = useTranslate();
  const action = need.action as HomeNeed["action"] & { type: "merge" };
  const actions = useHostedGateActions({
    gate,
    block: Boolean(block),
    onSentBack: () => onDone(need.key, "Sent back"),
  });

  const card = gate.card;
  const size = changeSize(need.title);
  const title = card?.title || need.shortTitle || t("Approve & merge");

  const primary = (() => {
    if (gate.loading && !card && !gate.memberRestricted && !gate.loadError) {
      return (
        <Button variant="primary" disabled loading>
          {t("Approve & merge")}
        </Button>
      );
    }
    if (gate.memberRestricted || !card) {
      return (
        <Button variant="primary" disabled>
          {t("Approve & merge")}
        </Button>
      );
    }
    if (card.managed_review !== undefined) {
      return <Button variant="primary" disabled>{t("Open delivery activity to continue")}</Button>;
    }
    if (card.state === "merging" || card.state === "merged") {
      return (
        <Button
          variant="primary"
          onClick={() => onDone(need.key, card.state === "merged" ? "Merged" : "Approved & queued")}
        >
          {t("Done")}
        </Button>
      );
    }
    if (card.state === "head_moved") {
      return (
        <Button variant="primary" onClick={() => void gate.refresh()}>
          {t("Review updated PR")}
        </Button>
      );
    }
    if (card.can_approve_and_merge) {
      const needsCodeEntry = actions.otpPromptOpen && Boolean(actions.challenge);
      return (
        <Button
          variant="primary"
          disabled={Boolean(block) || actions.busy !== null || (needsCodeEntry && actions.otpCode.length !== 6)}
          loading={actions.busy === "merge" || actions.busy === "verify_merge" || actions.busy === "send_code"}
          title={block ? t(READ_ONLY_COPY) : undefined}
          onClick={() =>
            void (actions.otpPromptOpen
              ? actions.verifyAndMerge()
              : actions.mergeWithFreshSession())
          }
        >
          {primaryMergeLabel(actions.otpPromptOpen, Boolean(actions.challenge), t)}
        </Button>
      );
    }
    return (
      <Button variant="primary" disabled title={block ? t(READ_ONLY_COPY) : undefined}>
        {t("Approve & merge")}
      </Button>
    );
  })();

  const secondary = (
    <>
      {card?.managed_review === undefined && card?.can_send_back && (
        <Button
          disabled={Boolean(block) || actions.busy !== null}
          title={block ? t(READ_ONLY_COPY) : undefined}
          onClick={() => actions.setSendBackOpen((open) => !open)}
        >
          {t("Send back…")}
        </Button>
      )}
      <Button
        disabled={Boolean(block)}
        title={block ? t(READ_ONLY_COPY) : undefined}
        onClick={() => {
          onAsk(need, `Please update ${action.issue} (${action.pr ?? action.issue}): `);
          onClose();
        }}
      >
        {t("Ask for changes…")}
      </Button>
    </>
  );

  return (
    <Shell
      need={need}
      verb="Approve & merge"
      title={title}
      subtitle={`${t("Ready")} ${waiting(need, t)}`}
      body={
        <HostedGateBody
          gate={gate}
          actions={actions}
          readOnly={Boolean(block)}
          whatChanges={size}
          lead={lead}
          showActions={false}
        />
      }
      foot={<Foot block={block} index={index} total={total} onClose={onClose} primary={primary} secondary={secondary} />}
    />
  );
}

/**
 * Mounts the live hosted merge-gate card inside the Issue PR tab when the
 * board supports `GET /api/approvals/gate`. Renders nothing on local daemons.
 */
export function HostedPrGateSection({
  detail,
  prRef,
  readOnly,
}: {
  detail: IssueDetail;
  prRef: string;
  readOnly: boolean;
}) {
  const t = useTranslate();
  const parsed = prTarget(prRef);
  const repo = parsed?.repo.toLowerCase();
  const gate = useHostedMergeGate({
    enabled: parsed !== null,
    pr: prRef,
    issue: detail.id,
    project: detail.project,
  });
  const selectionKey = `${detail.project}/${detail.id}/${repo}#${parsed?.number}`;
  const pinned = useRef<{ key: string; head: string | null }>({ key: selectionKey, head: null });
  if (pinned.current.key !== selectionKey) pinned.current = { key: selectionKey, head: null };
  const card = gate.card?.managed_review !== undefined ? gate.card : null;
  if (!pinned.current.head && card && parsed && card.project === detail.project &&
      card.issue === detail.id && card.repo === repo && card.pr === parsed.number) {
    pinned.current.head = card.details.head_sha;
  }
  const target = card && repo && parsed && detail.project && pinned.current.head ? {
    project: detail.project, issue: detail.id, repo, pr: parsed.number, head: pinned.current.head,
  } : undefined;
  const actions = useHostedGateActions({
    gate,
    block: readOnly,
    target,
  });

  if (gate.supported !== true) return null;

  return (
    <section className="card p-4 grid gap-3" aria-label={t("Hosted merge gate")}>
      <h2 className="text-cardtitle font-semibold text-ink-100 m-0">{t("Hosted merge gate")}</h2>
      <HostedGateBody gate={gate} actions={actions} readOnly={readOnly} target={target} showActions />
    </section>
  );
}

export function HostedDeliveryActivityDrawer({ target, readOnly, onOpenIssue, onClose, onChange }: {
  target: ManagedTarget & { title: string };
  readOnly: boolean;
  onOpenIssue?: (issue: string) => void;
  onClose: () => void;
  onChange: () => void;
}) {
  const t = useTranslate();
  const gate = useHostedMergeGate({
    enabled: true,
    pr: `https://github.com/${target.repo}/pull/${target.pr}`,
    project: target.project,
    issue: target.issue,
    head: target.head,
  });
  const actions = useHostedGateActions({ gate, block: readOnly, target, onChange });
  return (
    <DrawerShell kind="delivery-activity" label={t("Delivery activity")} title={target.title}
      subtitle={`${target.issue} · ${target.repo}#${target.pr}`} scrim="board" modal trapFocus
      onClose={onClose}>
      {gate.supported === false ? <p className="rv-note">{t("Managed delivery is unavailable.")}</p> :
        <HostedGateBody gate={gate} actions={actions} readOnly={readOnly} target={target} managedOnly />}
      {onOpenIssue && <Button size="sm" variant="ghost" onClick={() => onOpenIssue(target.issue)}>{t("Open issue")}</Button>}
    </DrawerShell>
  );
}
