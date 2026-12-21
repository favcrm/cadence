import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { api, type HostedStepUpChallenge } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import {
  hostedGateRefusal,
  makeRequestId,
  managedPhase,
  matchesTarget,
  type HostedMergeGateState,
  type ManagedTarget,
} from "./hostedMergeGateModel";

export interface HostedGateActions {
  busy: "send_code" | "verify_merge" | "merge" | "revoke" | "send_back" | "reviews" | null;
  challenge: HostedStepUpChallenge | null;
  otpPromptOpen: boolean;
  otpCode: string;
  setOtpCode: (next: string) => void;
  sendBackOpen: boolean;
  setSendBackOpen: (updater: (v: boolean) => boolean) => void;
  revokeOpen: boolean;
  setRevokeOpen: (updater: (v: boolean) => boolean) => void;
  error: string | null;
  notice: string | null;
  sendCode: () => Promise<void>;
  mergeWithFreshSession: () => Promise<void>;
  verifyAndMerge: () => Promise<void>;
  revoke: (reason: string) => Promise<void>;
  sendBack: (reason: string) => Promise<void>;
  startReviews: () => Promise<void>;
}

export function useHostedGateActions(params: {
  gate: HostedMergeGateState;
  block: boolean;
  onSentBack?: (reason: string) => void;
  target?: ManagedTarget;
  onChange?: () => void;
}): HostedGateActions {
  const t = useTranslate();
  const { gate, block, onSentBack, target, onChange } = params;
  const card = gate.card;

  const [busy, setBusy] = useState<HostedGateActions["busy"]>(null);
  const [challenge, setChallenge] = useState<HostedStepUpChallenge | null>(null);
  const [reactiveOtpOpen, setReactiveOtpOpen] = useState(false);
  const [otpCode, setOtpCodeState] = useState("");
  const [sendBackOpen, setSendBackOpen] = useState(false);
  const [revokeOpen, setRevokeOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const attemptRef = useRef<{ key: string; requestId: string } | null>(null);
  const targetKey = card ? `${card.project}/${card.issue}/${card.repo}#${card.pr}@${card.details.head_sha}` : "";

  useEffect(() => {
    setChallenge(null);
    setReactiveOtpOpen(false);
    setOtpCodeState("");
    setRevokeOpen(false);
    attemptRef.current = null;
  }, [targetKey]);

  const getRequestId = useCallback((): string => {
    if (attemptRef.current && attemptRef.current.key === targetKey) {
      return attemptRef.current.requestId;
    }
    const next = { key: targetKey, requestId: makeRequestId() };
    attemptRef.current = next;
    return next.requestId;
  }, [targetKey]);

  const startReviews = useCallback(async () => {
    if (!card || !target || block || busy || gate.loading || gate.loadError || !matchesTarget(card, target) || managedPhase(card) !== "not_started") return;
    setBusy("reviews");
    setError(null);
    setNotice(null);
    try {
      const receipt = await api.startManagedReviews({ project: target.project, issue: target.issue, repo: target.repo, pr: target.pr, head: target.head });
      if (receipt.ok !== true || typeof receipt.run_id !== "string" || !receipt.run_id || typeof receipt.duplicate !== "boolean" || !Array.isArray(receipt.jobs)) {
        throw new Error("Invalid review launch receipt");
      }
      setNotice(`${t(receipt.duplicate ? "Managed review run already accepted." : "Managed review run accepted.")} ${receipt.run_id}`);
      onChange?.();
      void resources.overview.refresh();
      void resources.issue(target.issue).invalidate();
      await gate.refresh();
    } catch (err) {
      setError(hostedGateRefusal(err, t));
      onChange?.();
      await gate.refresh();
    } finally {
      setBusy(null);
    }
  }, [card, target, block, busy, gate, onChange, t]);

  const setOtpCode = useCallback((raw: string) => {
    setOtpCodeState(raw.replace(/\D+/g, "").slice(0, 6));
  }, []);

  const sendCode = useCallback(async () => {
    if (block || busy || (target && (!card || !matchesTarget(card, target)))) return;
    setBusy("send_code");
    setError(null);
    setNotice(null);
    try {
      const next = await api.sendApprovalStepUp();
      setChallenge(next);
      setReactiveOtpOpen(true);
      setOtpCodeState("");
    } catch (err) {
      setError(hostedGateRefusal(err, t));
    } finally {
      setBusy(null);
    }
  }, [block, busy, card, target, t]);

  const performMerge = useCallback(async () => {
    if (!card || block || (target && !matchesTarget(card, target))) return;
    const phase = managedPhase(card);
    if (card.managed_review !== undefined && (!target || gate.loading || gate.loadError || (phase !== "ready_to_queue" && phase !== "ready_for_approval"))) return;
    const requestId = getRequestId();
    try {
      const receipt = await api.approveAndMerge({
        repo: card.repo,
        pr: card.pr,
        head: card.details.head_sha,
        issue: card.issue || undefined,
        project: card.project || undefined,
        request_id: requestId,
        ...(card.managed_review !== undefined ? { intent: phase === "ready_to_queue" ? "queue" as const : "approve_and_queue" as const } : {}),
      });
      if (!receipt || receipt.ok !== true || typeof receipt.queued !== "boolean" || typeof receipt.auto_merge_enabled !== "boolean") {
        throw new Error(t("The merge request outcome could not be confirmed. Refresh the gate before trying again."));
      }
      attemptRef.current = null;
      setChallenge(null);
      setReactiveOtpOpen(false);
      setOtpCodeState("");
      setNotice(receipt.queued
        ? t("Queued for merge.")
        : receipt.auto_merge_enabled
          ? t("Merge requested; auto-merge is enabled, but the PR is not yet queued.")
          : t("Merge request accepted; the PR is not yet queued."));
      onChange?.();
      void resources.overview.refresh();
      if (card.issue) void resources.issue(card.issue).invalidate();
      await gate.refresh();
    } catch (err) {
      if (err instanceof ApiError && err.status === 403 && err.code === "step_up_required") {
        setReactiveOtpOpen(true);
        try {
          const next = await api.sendApprovalStepUp();
          setChallenge(next);
          setOtpCodeState("");
        } catch (sendErr) {
          setError(hostedGateRefusal(sendErr, t));
        }
        return;
      }
      if (err instanceof ApiError && err.status === 409 && err.code === "head_moved") {
        attemptRef.current = null;
        setChallenge(null);
        setReactiveOtpOpen(false);
        setOtpCodeState("");
        setError(hostedGateRefusal(err, t));
        await gate.refresh();
        return;
      }
      setError(hostedGateRefusal(err, t));
      if (target) {
        onChange?.();
        await gate.refresh();
      }
    }
  }, [card, block, target, onChange, getRequestId, gate, t]);

  const mergeWithFreshSession = useCallback(async () => {
    if (!card || block || busy) return;
    setBusy("merge");
    setError(null);
    setNotice(null);
    try {
      await performMerge();
    } finally {
      setBusy(null);
    }
  }, [card, block, busy, performMerge]);

  const verifyAndMerge = useCallback(async () => {
    if (!card || block || busy || (target && !matchesTarget(card, target))) return;
    if (!challenge) {
      await sendCode();
      return;
    }
    const clean = otpCode.replace(/\D+/g, "");
    if (clean.length !== 6) {
      setError(t("Enter the 6-digit verification code."));
      return;
    }
    setBusy("verify_merge");
    setError(null);
    setNotice(null);
    try {
      await api.verifyApprovalStepUp(challenge.challenge_id, clean);
      await performMerge();
    } catch (err) {
      setError(hostedGateRefusal(err, t));
    } finally {
      setBusy(null);
    }
  }, [card, block, busy, target, challenge, otpCode, sendCode, performMerge, t]);

  const revoke = useCallback(
    async (reason: string) => {
      const approvalId = card?.details.approval_id;
      if (!card || target || card.managed_review !== undefined || !approvalId || block || busy) return;
      setBusy("revoke");
      setError(null);
      setNotice(null);
      try {
        const res = await api.revokeApproval(approvalId, reason);
        setRevokeOpen(() => false);
        setNotice(
          res.outcome === "already_merged"
            ? t("Pull request already merged before revocation could dequeue it.")
            : t("Merge stopped and approval revoked."),
        );
        void resources.overview.refresh();
        if (card.issue) void resources.issue(card.issue).invalidate();
        await gate.refresh();
      } catch (err) {
        setError(hostedGateRefusal(err, t));
      } finally {
        setBusy(null);
      }
    },
    [card, target, block, busy, gate, t],
  );

  const sendBack = useCallback(
    async (reason: string) => {
      if (!card || block || busy) return;
      setBusy("send_back");
      setError(null);
      setNotice(null);
      try {
        const res = await api.sendBackApproval({
          project: card.project,
          issue: card.issue,
          reason,
          repo: card.repo,
          pr: card.pr,
        });
        setSendBackOpen(() => false);
        void resources.overview.refresh();
        if (card.issue) void resources.issue(card.issue).invalidate();
        onSentBack?.(reason);
        setNotice(
          res.outcome === "already_merged"
            ? t("Sent back, though the pull request had already merged.")
            : t("Sent back for changes."),
        );
        await gate.refresh();
      } catch (err) {
        setError(hostedGateRefusal(err, t));
      } finally {
        setBusy(null);
      }
    },
    [card, block, busy, gate, onSentBack, t],
  );

  const otpPromptOpen = Boolean(
    card && !block && (card.managed_review === undefined ? card.can_approve_and_merge : ["ready_to_queue", "ready_for_approval"].includes(managedPhase(card) ?? "")) && (!card.step_up_fresh || reactiveOtpOpen),
  );

  return {
    busy,
    challenge,
    otpPromptOpen,
    otpCode,
    setOtpCode,
    sendBackOpen,
    setSendBackOpen,
    revokeOpen,
    setRevokeOpen,
    error,
    notice,
    sendCode,
    mergeWithFreshSession,
    verifyAndMerge,
    revoke,
    sendBack,
    startReviews,
  };
}
