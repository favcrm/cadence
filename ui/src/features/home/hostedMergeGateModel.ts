import { useCallback, useEffect, useMemo, useRef } from "react";
import { ApiError } from "../../lib/apiError";
import type { ApproveCardView } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import {
  approvalGateKey,
  fetchHostedGateResult,
  lastApprovalGateError,
} from "../../lib/hostedGate";
import { resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import { prTarget } from "./ApproveHead";

export type TranslateFn = (key: string) => string;

const GATE_REFUSAL_MESSAGES: Record<string, string> = {
  review_launch_unavailable: "Review launch could not be confirmed. Refresh the gate before trying again.",
  invalid_code: "That 6-digit code did not match. Check the email and try again.",
  expired_code: "That verification code has expired. Send a new code and try again.",
  challenge_not_found: "Verification challenge expired or missing. Send a new 6-digit code.",
  challenge_consumed: "That verification code was already used. Send a new code and try again.",
  too_many_attempts: "Too many verification attempts. Wait a few minutes or send a new code.",
  rate_limited: "Too many verification emails requested. Wait a moment before resending.",
  step_up_required: "Email verification is required before approving and queuing this merge.",
  email_delivery_unavailable: "Could not send the verification email right now. Try again shortly.",
  email_not_configured: "Owner verification email is not configured for this workspace.",
  no_verified_email: "Owner verification email is not configured for this workspace.",
  member_role: "Only the board's owner can approve or publish.",
  owner_required: "Only the board's owner can approve or publish.",
  approver_not_allowed: "Only the board's owner can approve or publish.",
  membership_changed: "Workspace membership changed. Refresh the gate and sign in again.",
  board_session_required: "Sign in to the hosted board again to continue.",
  origin_refused: "Request origin was refused. Reload this hosted board page and try again.",
  project_not_authorized: "This project is not authorized on the hosted merge gate.",
  project_policy_unavailable: "Project merge policy is unavailable. Check workspace policy setup and try again.",
  head_moved: "Pull request updated — a new commit was pushed.",
  request_conflict: "An approval request is already in flight or conflicted. Refresh the gate and retry.",
  gate_refused: "Merge gate refused this pull request. Review the checks above and refresh the gate.",
  queue_unconfirmed: "The merge request outcome could not be confirmed. Refresh the gate before trying again.",
  enqueue_in_progress: "Queue status unconfirmed. Check the pull request before trying again.",
  merge_queue_unavailable: "GitHub queue unavailable",
  already_approved: "This commit already has an approval recorded. Refresh the gate for current status.",
  approval_revoked: "This approval was already revoked.",
  already_revoked: "This approval was already revoked.",
  scope_approval_required: "This pull request needs an active ticket scope approval before delegated merge.",
  not_delegable: "This pull request touches paths that require direct owner approval.",
  project_archived: "This project is archived and no longer accepts merge approvals.",
  not_board_revocable: "This approval was not issued from the hosted board and cannot be revoked here.",
  repo_not_bound: "Repository is not bound to this hosted workspace.",
  issue_not_found: "Issue was not found on this hosted board.",
  pr_not_found: "Pull request was not found in the bound repository.",
  project_not_found: "Project was not found on this hosted workspace.",
  not_found: "The requested approval or pull request record was not found.",
  capability_unavailable: "Hosted merge service is temporarily unavailable. Try again shortly.",
  unavailable: "Hosted merge service is temporarily unavailable. Try again shortly.",
};

export function apiErrorCodes(err: ApiError): string[] {
  return [err.check, err.code].filter((value): value is string => Boolean(value && value.trim()));
}

export function hostedGateRefusal(err: unknown, t: TranslateFn): string {
  if (err instanceof ApiError) {
    for (const code of apiErrorCodes(err)) {
      const mapped = GATE_REFUSAL_MESSAGES[code];
      if (mapped) return t(mapped);
    }
    if (err.status === 401) return t("Sign in to the hosted board again to continue.");
    if (err.status === 429) return t("Too many requests right now. Wait a moment and try again.");
    if (err.status === 503) return t("Hosted merge service is temporarily unavailable. Try again shortly.");
    const msg = err.message.trim();
    if (msg && !/^\s*</.test(msg)) return msg;
    return t("Hosted merge request was refused.");
  }
  if (err instanceof Error) {
    const msg = err.message.trim();
    if (msg && !/^\s*</.test(msg)) return msg;
  }
  return t("Hosted merge request failed.");
}

export function primaryMergeLabel(otpPromptOpen: boolean, hasChallenge: boolean, t: TranslateFn): string {
  if (!otpPromptOpen) return t("Approve & merge");
  return hasChallenge ? t("Verify & merge") : t("Send 6-digit code");
}

export function makeRequestId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `req_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
}

export type ManagedTarget = { project: string; issue: string; repo: string; pr: number; head: string };

export function matchesTarget(card: ApproveCardView, target: ManagedTarget): boolean {
  return card.project === target.project && card.issue === target.issue &&
    card.repo === target.repo && card.pr === target.pr &&
    card.details.head_sha === target.head &&
    (card.details.live_head_sha ?? card.details.head_sha) === target.head &&
    /^[0-9a-f]{40}$/i.test(target.head);
}

export function managedPhase(card: ApproveCardView): string | null {
  const review = card.managed_review;
  return review && typeof review.phase === "string" && Array.isArray(review.slots)
    ? review.phase : null;
}

export interface HostedMergeGateState {
  supported: boolean | null;
  loading: boolean;
  card: ApproveCardView | null;
  memberRestricted: boolean;
  loadError: string | null;
  refresh: () => Promise<ApproveCardView | null>;
}

export function useHostedMergeGate(params: {
  enabled: boolean;
  pr: string | null;
  head?: string | null;
  issue?: string | null;
  project?: string | null;
}): HostedMergeGateState {
  const t = useTranslate();
  const tRef = useRef(t);
  tRef.current = t;
  const target = params.enabled ? prTarget(params.pr) : null;
  const repo = target?.repo.toLowerCase() ?? null;
  const prNumber = target?.number ?? null;
  const project = params.project && params.project !== "all" ? params.project : undefined;
  const issue = params.issue || undefined;
  const head = params.head && params.head.trim() ? params.head.trim() : undefined;

  const gateKey = useMemo(
    () =>
      params.enabled && repo && prNumber !== null
        ? approvalGateKey({ repo, pr: prNumber, project, issue, head })
        : null,
    [params.enabled, repo, prNumber, project, issue, head],
  );
  const gateResource = useMemo(
    () => (gateKey ? resources.approvalGate(gateKey) : null),
    [gateKey],
  );
  const gateState = useMaybeResource(gateResource);

  useEffect(() => {
    if (gateResource) void gateResource.revalidate();
  }, [gateResource]);

  const refresh = useCallback(async (): Promise<ApproveCardView | null> => {
    if (!gateResource || !repo || prNumber === null) return null;
    await gateResource.refreshUsing(() =>
      fetchHostedGateResult({ repo, pr: prNumber, project, issue, head }, { fresh: true }),
    );
    const snap = gateResource.get();
    return snap.data?.kind === "card" ? snap.data.card : null;
  }, [gateResource, repo, prNumber, project, issue, head]);

  if (!gateResource || !gateState) {
    return {
      supported: false,
      loading: false,
      card: null,
      memberRestricted: false,
      loadError: null,
      refresh,
    };
  }

  const supported =
    gateState.data?.kind === "unsupported"
      ? false
      : gateState.data !== null || gateState.error !== null
        ? true
        : null;
  const loading = Boolean(
    !gateState.data && !gateState.error && (gateState.inFlight || gateState.status === "loading"),
  );
  const card = gateState.data?.kind === "card" && !gateState.error ? gateState.data.card : null;
  const memberRestricted = gateState.data?.kind === "member_restricted" && !gateState.error;
  const loadError = gateState.error
    ? hostedGateRefusal(lastApprovalGateError(gateKey!) ?? new Error(gateState.error), tRef.current)
    : null;

  return {
    supported,
    loading,
    card,
    memberRestricted,
    loadError,
    refresh,
  };
}
