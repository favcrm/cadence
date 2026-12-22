import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useLocale } from "../../../lib/locale";
import { useTextAssist } from "../../../lib/useTextAssist";
import { useWhatsAppUnread } from "../../app-shell/whatsappUnread";
import { object, type LinkedStagedAttachment } from "./screenServices";
import {
  WHATSAPP_REPLY_INSET_MAX,
  type WhatsAppComposeProvider,
  type WhatsAppReplyBounds,
} from "./screenProtocol";
import {
  ACCEPTED_POLL_DELAYS_MS,
  ATTACH_ACCEPT,
  AUTO_POLL_DELAYS_MS,
  EFFECT,
  OFFICIAL_EFFECT,
  VERIFY_HINT_DELAY_MS,
  readWhatsAppDraft,
  receiptKey,
  recipientFor,
  recordedState,
  replyRecovery,
  sameRecipient,
  settleReceipt,
  writeWhatsAppDraft,
  type Outcome,
  type Recipient,
  type RecipientCheck,
  type WhatsAppReplySelection,
} from "./whatsappReplyStore";
import {
  attachmentBadge,
  deriveReplyStatus,
  replyTextareaPlaceholder,
  stageRefusalMessage,
  validateLocalAttachment,
} from "./whatsappReplyView";
import {
  WhatsAppReplyAttachmentCard,
  WhatsAppReplyRecipientBar,
  WhatsAppReplyStatusBanner,
  WhatsAppReplyToolbar,
} from "./WhatsAppReplyStatusAndAttachment";
import "./whatsAppReplyComposer.css";

export type { WhatsAppReplySelection } from "./whatsappReplyStore";
export { getWhatsAppDraftPreviews, subscribeWhatsAppDrafts } from "./whatsappReplyStore";

export default function WhatsAppReplyComposer({ selection, bounds, inset }: { selection: WhatsAppReplySelection; bounds?: WhatsAppReplyBounds | null; inset?: { px: number; seq: number } }) {
  const { locale } = useLocale();
  const zh = locale === "zh-TW";
  const provider: WhatsAppComposeProvider = selection.provider ?? "linked";
  const isOfficial = provider === "official";
  const draftKeyScope = selection.preserveTextDrafts && selection.draftScope ? selection.draftScope : null;
  const draftIdentity = draftKeyScope ? `${draftKeyScope}\u0000${provider}\u0000${selection.conversationId}` : null;
  const [verification, setVerification] = useState<RecipientCheck>();
  const [showCheckingHint, setShowCheckingHint] = useState(false);
  const [retry, setRetry] = useState<{ bound?: Recipient }>();
  const [text, setTextState] = useState(() =>
    draftKeyScope ? readWhatsAppDraft(draftKeyScope, provider, selection.conversationId) : "",
  );
  const prevDraftIdentity = useRef(draftIdentity);
  useLayoutEffect(() => {
    if (prevDraftIdentity.current === draftIdentity) return;
    prevDraftIdentity.current = draftIdentity;
    setTextState(draftKeyScope ? readWhatsAppDraft(draftKeyScope, provider, selection.conversationId) : "");
  }, [draftIdentity, draftKeyScope, provider, selection.conversationId]);
  function setText(next: string): void {
    setTextState(next);
    if (draftKeyScope) writeWhatsAppDraft(draftKeyScope, provider, selection.conversationId, next);
  }
  const [pendingOp, setPendingOp] = useState<"send" | "check" | null>(null);
  const busy = pendingOp !== null;
  const sending = pendingOp === "send";
  const checking = pendingOp === "check";
  const [staleRecipient, setStaleRecipient] = useState(false);
  const [windowClosedError, setWindowClosedError] = useState(false);
  const [attempt, setAttempt] = useState<{ effectId: string | null; outcome: Outcome } | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [attachment, setAttachment] = useState<LinkedStagedAttachment | null>(null);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [staging, setStaging] = useState(false);
  const [attachError, setAttachError] = useState<string | null>(null);
  const running = useRef(false);
  const pointer = useRef(false);
  const input = useRef<HTMLTextAreaElement>(null);
  const mirror = useRef<HTMLDivElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const dock = useRef<HTMLDivElement>(null);
  const size = useRef({ measured: -1, room: 0, seq: undefined as number | undefined });
  const stagedIdRef = useRef<string | null>(null);
  const previewUrlRef = useRef<string | null>(null);
  const mountedRef = useRef(true);
  const pollTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const acceptedPollTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const draftDirtyRef = useRef(false);
  const latestSelection = useRef(selection);
  latestSelection.current = selection;

  function clearTimer(ref: { current: ReturnType<typeof setTimeout> | null }) {
    if (ref.current !== null) {
      clearTimeout(ref.current);
      ref.current = null;
    }
  }
  const overlay = selection.announceInset !== undefined;
  const hidden = bounds === null || (overlay && bounds === undefined);
  useLayoutEffect(() => {
    const node = dock.current;
    const announce = selection.announceInset;
    if (!announce || !node) return;
    const state = size.current;
    const publish = (entries?: ResizeObserverEntry[]) => {
      const observed = entries?.[0]?.borderBoxSize?.[0]?.blockSize;
      const height = typeof observed === "number" && observed >= 0 ? observed : node.getBoundingClientRect().height;
      const px = Math.min(WHATSAPP_REPLY_INSET_MAX, Math.ceil(height));
      if (px !== state.measured) {
        state.measured = px;
        // A shrink can already be in flight when the next grow arrives.
        // Narrow the paint fence before the frame is allowed to reclaim room.
        state.room = Math.min(state.room, px);
        state.seq = announce(px);
      }
      if (inset && inset.seq === state.seq) state.room = inset.px;
      const nextInset = state.room === 0 ? "empty" : state.room < height ? "partial" : "full";
      if (node.dataset.inset !== nextInset) node.dataset.inset = nextInset;
      const nextRoom = `${state.room}px`;
      if (node.style.getPropertyValue("--wa-reply-room") !== nextRoom) {
        node.style.setProperty("--wa-reply-room", nextRoom);
      }
    };
    publish();
    const observer = new ResizeObserver(publish);
    observer.observe(node, { box: "border-box" });
    return () => observer.disconnect();
  }, [selection, inset, hidden]);
  const group = !isOfficial && selection.conversationId.endsWith("@g.us");
  const recipient = verification?.recipient;
  const windowClosed = isOfficial && (windowClosedError || verification?.windowClosed === true);
  const availability = verification === undefined ? "checking" : recipient && !staleRecipient && !windowClosed ? "verified" : "blocked";
  const resolvingConfirm = confirming && attempt?.outcome === "uncertain";
  const locked = attempt?.outcome === "uncertain" && !resolvingConfirm;
  const readOnly = busy || resolvingConfirm || locked || availability !== "verified";
  const isAudio = !isOfficial && attachment?.kind === "audio";
  const audioHasCaption = isAudio && text !== "";
  const textareaReadOnly = readOnly || (isAudio && text === "");
  const disabled = readOnly || staging || audioHasCaption || (!text.trim() && (isOfficial || !attachment));
  const [assistExpiryTick, setAssistExpiryTick] = useState(0);
  const freeformExpiry = recipient?.freeformUntil ? Date.parse(recipient.freeformUntil) : NaN;
  useEffect(() => {
    if (!isOfficial || !Number.isFinite(freeformExpiry)) return;
    const remaining = freeformExpiry - Date.now();
    if (remaining <= 0) return;
    const timer = setTimeout(() => setAssistExpiryTick(tick => tick + 1), Math.min(remaining, 2_147_483_647));
    return () => clearTimeout(timer);
  }, [isOfficial, freeformExpiry, assistExpiryTick]);
  const assistEnabled = !hidden && !textareaReadOnly && !staging && !attachment && selection.current() &&
    (!isOfficial || !Number.isFinite(freeformExpiry) || freeformExpiry > Date.now());
  const assistState = useRef({ selection, recipient, enabled: assistEnabled });
  const unreadSnapshot = useWhatsAppUnread().get(selection.draftScope ?? "");
  const unreadRevision = useRef<{ scope: string; value: string | undefined }>({ scope: "", value: undefined });
  const unreadScope = `${selection.draftScope ?? ""}\u0000${provider}\u0000${selection.conversationId}`;
  if (unreadRevision.current.scope !== unreadScope) unreadRevision.current = { scope: unreadScope, value: undefined };
  if (unreadSnapshot?.provider === provider && unreadSnapshot.latest?.conversationId === selection.conversationId) {
    const latest = unreadSnapshot.latest;
    unreadRevision.current.value = JSON.stringify([latest.lastInboundAt, latest.unreadCount, latest.preview, latest.mediaKind, latest.fileName, latest.ptt]);
  }
  assistState.current = { selection, recipient, enabled: assistEnabled };
  const assist = useTextAssist({
    editor: input,
    purpose: "whatsapp_reply",
    scope: `${selection.receiptScope}\u0000${provider}\u0000${selection.conversationId}`,
    draft: text,
    enabled: assistEnabled,
    invalidationKey: unreadRevision.current.value,
    maxLength: 4096,
    getContext: async signal => {
      const expected = recipient;
      const current = () => !signal.aborted && selection.current() &&
        assistState.current.selection === selection && assistState.current.enabled &&
        !!expected && sameRecipient(assistState.current.recipient ?? null, expected);
      if (!expected || !selection.actionToken || !current()) return null;
      const readRevision = async (readSignal: AbortSignal): Promise<string | null> => {
        const live = await recipientFor(selection, isOfficial ? selection.conversationId : expected.workRef, readSignal);
        if (readSignal.aborted || !current() || live.windowClosed || !sameRecipient(live.recipient, expected)) return null;
        const result = await selection.services.call("whatsapp.messages", {
          provider, conversation_id: selection.conversationId, limit: 10,
        }, { signal: readSignal });
        if (readSignal.aborted || !current() || !result.ok || !object(result.data) ||
            result.data.contract !== "agenticos.whatsapp-door.v1" || !Array.isArray(result.data.messages) ||
            result.data.messages.length > 10 || result.data.messages.length === 0) return null;
        const bytes = new TextEncoder().encode(JSON.stringify(result.data.messages));
        const hash = await crypto.subtle.digest("SHA-256", bytes);
        return current() && !readSignal.aborted ? Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, "0")).join("") : null;
      };
      const revision = await readRevision(signal);
      if (!revision || !current()) return null;
      return {
        action_token: selection.actionToken,
        context: { kind: "whatsapp_thread" as const, provider, conversation_id: selection.conversationId, message_revision: revision },
        current: async (readSignal: AbortSignal) => await readRevision(readSignal) === revision,
      };
    },
  });
  useLayoutEffect(() => {
    if (assist.suffix && mirror.current && input.current) {
      mirror.current.scrollTop = input.current.scrollTop;
      mirror.current.scrollLeft = input.current.scrollLeft;
    }
  }, [assist.suffix]);

  function replacePreview(next: string | null) {
    if (previewUrlRef.current && typeof URL.revokeObjectURL === "function") {
      URL.revokeObjectURL(previewUrlRef.current);
    }
    previewUrlRef.current = next;
    setPreviewUrl(next);
  }

  function clearAttachment(deleteServer = true) {
    const currentId = stagedIdRef.current ?? attachment?.attachment_id ?? null;
    stagedIdRef.current = null;
    setAttachment(null);
    setAttachError(null);
    replacePreview(null);
    if (fileInput.current) fileInput.current.value = "";
    if (deleteServer && currentId) {
      void latestSelection.current.services.deleteStagedWhatsAppMedia(currentId, latestSelection.current.provider);
    }
  }

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearTimer(pollTimerRef);
      clearTimer(acceptedPollTimerRef);
      if (previewUrlRef.current && typeof URL.revokeObjectURL === "function") {
        URL.revokeObjectURL(previewUrlRef.current);
      }
      if (stagedIdRef.current) {
        void latestSelection.current.services.deleteStagedWhatsAppMedia(stagedIdRef.current, latestSelection.current.provider);
      }
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    const bound = retry?.bound;
    setWindowClosedError(false);
    if (!bound) {
      clearTimer(pollTimerRef);
      clearTimer(acceptedPollTimerRef);
      setConfirming(false);
      setAttempt(null);
    }
    void recipientFor(selection, bound && !isOfficial ? bound.workRef : selection.conversationId).then(check => {
      if (cancelled || !selection.current()) return;
      const value = check.recipient;
      if (bound && !sameRecipient(value, bound)) {
        if (check.retryable) setVerification({ ...check, bound });
        else {
          setStaleRecipient(true);
          setVerification({ recipient: bound });
        }
        return;
      }
      // A retry verifies the current draft; restore only unresolved uncertain locks.
      if (!bound && value) {
        const pending = replyRecovery.get(receiptKey(selection, value));
        if (pending) setAttempt({ effectId: pending, outcome: "uncertain" });
      }
      setVerification(check);
    });
    return () => { cancelled = true; };
  }, [selection, retry, isOfficial]);
  useLayoutEffect(() => {
    if (bounds === null) return;
    const box = input.current;
    if (!box) return;
    if (!text) {
      if (box.style.height) box.style.height = "";
      return;
    }
    box.style.height = "auto";
    box.style.height = `${box.scrollHeight}px`;
  }, [bounds, text, recipient, attachment]);
  const draftDirty = draftKeyScope ? false : !!text;
  const blockingDirty = draftDirty || !!attachment || busy || staging;
  draftDirtyRef.current = blockingDirty;
  useLayoutEffect(() => { selection.announce(blockingDirty); }, [selection, blockingDirty]);
  useEffect(() => { selection.announceAvailability?.(availability); }, [selection, availability]);
  useEffect(() => {
    if (availability !== "checking") {
      setShowCheckingHint(false);
      return;
    }
    setShowCheckingHint(false);
    const timer = setTimeout(() => {
      if (mountedRef.current) setShowCheckingHint(true);
    }, VERIFY_HINT_DELAY_MS);
    return () => clearTimeout(timer);
  }, [availability, selection]);

  async function pickFile(file: File | undefined) {
    if (!file || readOnly || staging || attachment || !selection.current()) return;
    if (fileInput.current) fileInput.current.value = "";
    const localError = validateLocalAttachment(file, zh);
    if (localError !== null) {
      setAttachError(localError);
      return;
    }
    setStaging(true);
    setAttachError(null);
    const res = await selection.services.stageWhatsAppMedia(file, provider);
    if (!selection.current()) {
      if (res.ok) void selection.services.deleteStagedWhatsAppMedia(res.data.attachment_id, provider);
      return;
    }
    if (!res.ok) {
      setAttachError(stageRefusalMessage(res.refusal.code, res.refusal.text, zh));
      setStaging(false);
      return;
    }
    if (res.data.kind === "image" && typeof URL.createObjectURL === "function") {
      replacePreview(URL.createObjectURL(file));
    }
    stagedIdRef.current = res.data.attachment_id;
    setAttachment(res.data);
    setStaging(false);
  }

  function handleStaleAttachment() {
    clearAttachment(false);
    setAttachError(zh ? "附件已過期或變更，請重新附加後再傳送。" : "The attached file expired or changed. Re-attach it before sending.");
  }

  function scheduleAcceptedUpgradePoll(effectId: string, step: number) {
    clearTimer(acceptedPollTimerRef);
    const delay = ACCEPTED_POLL_DELAYS_MS[step];
    if (delay === undefined) return;
    acceptedPollTimerRef.current = setTimeout(() => {
      acceptedPollTimerRef.current = null;
      void (async () => {
        if (!mountedRef.current || !latestSelection.current.current() || running.current) return;
        try {
          const res = await latestSelection.current.services.call("whatsapp.reply.status", { provider, effect_id: effectId });
          if (!mountedRef.current || !latestSelection.current.current()) return;
          const recorded = recordedState(res.ok && object(res.data) ? (res.data.state ?? res.data.status) : null);
          if (recorded === "sent") {
            latestSelection.current.announce(draftDirtyRef.current, true);
            setAttempt(curr => {
              if (curr?.effectId !== effectId || curr.outcome !== "accepted") return curr;
              return { effectId, outcome: "sent" };
            });
            return;
          }
          if (recorded === "failed") {
            setAttempt({ effectId, outcome: "failed" });
            return;
          }
        } catch {
          // Silent poll tolerates transient read errors and retries within bounded steps.
        }
        if (!mountedRef.current || !latestSelection.current.current()) return;
        if (step + 1 < ACCEPTED_POLL_DELAYS_MS.length) {
          scheduleAcceptedUpgradePoll(effectId, step + 1);
        }
      })();
    }, delay);
  }

  function scheduleAutoStatusCheck(verifiedKey: string, effectId: string, step: number) {
    clearTimer(pollTimerRef);
    const delay = AUTO_POLL_DELAYS_MS[step];
    if (delay === undefined) {
      setConfirming(false);
      return;
    }
    pollTimerRef.current = setTimeout(() => {
      pollTimerRef.current = null;
      void (async () => {
        if (!mountedRef.current || !latestSelection.current.current() || running.current) {
          if (mountedRef.current && latestSelection.current.current()) setConfirming(false);
          return;
        }
        try {
          const res = await latestSelection.current.services.call("whatsapp.reply.status", { provider, effect_id: effectId });
          if (!mountedRef.current || !latestSelection.current.current()) return;
          const recorded = recordedState(res.ok && object(res.data) ? (res.data.state ?? res.data.status) : null);
          if (recorded === "sent" || recorded === "accepted" || recorded === "failed") {
            settleReceipt(verifiedKey, effectId, recorded);
            setConfirming(false);
            setAttempt({ effectId, outcome: recorded });
            latestSelection.current.announce(draftDirtyRef.current, true);
            if (recorded === "accepted" && !group) scheduleAcceptedUpgradePoll(effectId, 0);
            return;
          }
        } catch {
          // Bounded poll falls back cleanly to manual check below.
        }
        if (!mountedRef.current || !latestSelection.current.current()) return;
        if (step + 1 < AUTO_POLL_DELAYS_MS.length) {
          scheduleAutoStatusCheck(verifiedKey, effectId, step + 1);
        } else {
          setConfirming(false);
        }
      })();
    }, delay);
  }

  async function send() {
    if (disabled || !recipient || running.current || !selection.current()) return;
    const key = receiptKey(selection, recipient);
    const pending = replyRecovery.get(key);
    if (pending) { setAttempt({ effectId: pending, outcome: "uncertain" }); return; }
    clearTimer(pollTimerRef);
    clearTimer(acceptedPollTimerRef);
    setConfirming(false);
    running.current = true;
    setPendingOp("send");
    setAttempt(null);
    setAttachError(null);
    const activeAttachment = isOfficial ? null : attachment;
    const draftText = activeAttachment?.kind === "audio" ? "" : text;
    const tempId = `tmp-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    const echoCreatedAt = new Date().toISOString();
    selection.announceOutboundEcho?.({
      phase: "pending",
      temp_id: tempId,
      conversation_id: selection.conversationId,
      provider,
      text: draftText,
      media_kind: activeAttachment?.kind ?? null,
      file_name: activeAttachment?.file_name ?? null,
      created_at: echoCreatedAt,
    });
    const args: Record<string, unknown> = {
      provider,
      conversation_id: selection.conversationId,
      text: draftText,
      ...(activeAttachment ? { attachments: [{ attachment_id: activeAttachment.attachment_id, sha256: activeAttachment.sha256 }] } : {}),
    };
    let effectId: string | null = null;
    let submitted = false;
    let staleAttachmentHandled = false;
    let windowClosedHandled = false;
    let outcome: Outcome = "unsent";
    try {
      const prepared = await selection.services.call("whatsapp.reply.prepare", args);
      if (!selection.current()) return;
      if (!prepared.ok) {
        if (isOfficial && prepared.refusal.code === "window_closed") {
          windowClosedHandled = true;
          setWindowClosedError(true);
        } else if (activeAttachment && (prepared.refusal.code === "facts_changed" || prepared.refusal.code === "not_found")) {
          staleAttachmentHandled = true;
          handleStaleAttachment();
        }
        return;
      }
      const prepData = object(prepared.data) ? prepared.data : null;
      const decision = prepData?.decision ?? null;
      const preparedOk = isOfficial
        ? (decision === "approved" || decision === "prepared" || decision === "granted")
        : decision === "prepared";
      const rawEffectId = prepData && typeof prepData.effect_id === "string" ? prepData.effect_id : null;
      if (!preparedOk || !rawEffectId || !(isOfficial ? OFFICIAL_EFFECT : EFFECT).test(rawEffectId)) return;
      effectId = rawEffectId;
      // Re-read the exact account epoch after prepare. Since a re-pair changes
      // workRef, a prepared effect cannot be carried to a different account.
      const [live, plan] = await Promise.all([
        recipientFor(selection, isOfficial ? selection.conversationId : recipient.workRef),
        selection.services.planner("whatsapp.reply.send", { ...args, effect_id: effectId }),
      ]);
      if (!selection.current()) return;
      if (isOfficial && live.windowClosed) {
        windowClosedHandled = true;
        setWindowClosedError(true);
        return;
      }
      if (!sameRecipient(live.recipient, recipient)) {
        if (live.retryable) setVerification({ ...live, bound: recipient });
        else setStaleRecipient(true);
        return;
      }
      if (!("run" in plan)) {
        if (isOfficial && plan.code === "window_closed") {
          windowClosedHandled = true;
          setWindowClosedError(true);
        } else if (activeAttachment && (plan.code === "facts_changed" || plan.code === "not_found")) {
          staleAttachmentHandled = true;
          handleStaleAttachment();
        }
        return;
      }
      const pendingEffect = replyRecovery.get(key);
      if (pendingEffect) { effectId = pendingEffect; outcome = "uncertain"; return; }
      // Retain the effect before starting confirm; navigation could win the response race.
      replyRecovery.set(key, effectId);
      // Only reached from the original trusted click or Enter, never a port callback.
      submitted = true;
      const result = await plan.run();
      if (!result.ok) {
        if (isOfficial && result.refusal.code === "window_closed") {
          outcome = "failed";
          windowClosedHandled = true;
          setWindowClosedError(true);
          return;
        }
        if (activeAttachment && (result.refusal.code === "facts_changed" || result.refusal.code === "not_found")) {
          outcome = "failed";
          staleAttachmentHandled = true;
          handleStaleAttachment();
          return;
        }
      }
      const rawState = result.ok && object(result.data)
        ? (object(result.data.reply) ? result.data.reply.state : result.data.status)
        : null;
      outcome = rawState === "failed" || rawState === "not_executed"
        ? "failed"
        : rawState === "accepted" || rawState === "pending"
          ? "accepted"
          : rawState === "sent"
            ? "sent"
            : "uncertain";
    } catch {
      if (submitted) outcome = "uncertain";
    } finally {
      running.current = false;
      if (submitted && effectId) settleReceipt(key, effectId, outcome);
      if (selection.current()) {
        const mayHaveSent = submitted && (outcome === "sent" || outcome === "accepted" || outcome === "uncertain");
        if (!staleAttachmentHandled && !windowClosedHandled) setAttempt({ effectId, outcome });
        if (mayHaveSent) {
          selection.announceOutboundEcho?.({
            phase: "sent",
            temp_id: tempId,
            conversation_id: selection.conversationId,
            provider,
            text: draftText,
            media_kind: activeAttachment?.kind ?? null,
            file_name: activeAttachment?.file_name ?? null,
            created_at: echoCreatedAt,
          });
          selection.onSentRefreshUnread?.();
          setText("");
          if (activeAttachment) {
            stagedIdRef.current = null;
            setAttachment(null);
            replacePreview(null);
          }
        } else {
          selection.announceOutboundEcho?.({
            phase: submitted && outcome === "failed" ? "failed" : "cancelled",
            temp_id: tempId,
            conversation_id: selection.conversationId,
            provider,
            text: draftText,
            media_kind: activeAttachment?.kind ?? null,
            file_name: activeAttachment?.file_name ?? null,
            created_at: echoCreatedAt,
          });
        }
        if (submitted && effectId && outcome === "uncertain") {
          setConfirming(true);
          scheduleAutoStatusCheck(key, effectId, 0);
        } else if (outcome === "accepted" && !group && effectId) {
          scheduleAcceptedUpgradePoll(effectId, 0);
        }
        setPendingOp(null);
        selection.announce(!mayHaveSent && (draftDirty || (!!attachment && !staleAttachmentHandled)), submitted);
      }
    }
  }

  async function check() {
    if (!attempt?.effectId || !recipient || running.current || !selection.current()) return;
    clearTimer(pollTimerRef);
    clearTimer(acceptedPollTimerRef);
    setConfirming(false);
    running.current = true;
    setPendingOp("check");
    const { effectId } = attempt;
    try {
      const result = await selection.services.call("whatsapp.reply.status", { provider, effect_id: effectId });
      if (!selection.current()) return;
      const recorded = recordedState(result.ok && object(result.data) ? (result.data.state ?? result.data.status) : null);
      // An inconclusive delivery check cannot un-confirm a known acceptance.
      const outcome = recorded === "uncertain" && attempt.outcome === "accepted" ? "accepted" : recorded;
      settleReceipt(receiptKey(selection, recipient), effectId, outcome);
      setAttempt({ effectId, outcome });
      if (outcome === "accepted" && !group) scheduleAcceptedUpgradePoll(effectId, 0);
      selection.announce(draftDirty || !!attachment, true);
    } finally {
      running.current = false;
      if (selection.current()) setPendingOp(null);
    }
  }

  const { note, statusTone, statusAlert, canCheckAction, sendSpinning, sendLabel } = deriveReplyStatus({
    zh,
    audioHasCaption,
    windowClosed,
    attachError,
    staleRecipient,
    sending,
    resolvingConfirm,
    locked,
    attempt,
  });

  return <div ref={dock} className="wa-reply-dock" hidden={hidden} data-positioned={bounds || overlay ? "" : undefined} data-overlay={overlay ? "" : undefined}
    style={bounds ? {
      marginLeft: `${bounds[0] / 100}%`, marginRight: `${(10000 - bounds[1]) / 100}%`,
      // Leave room for the heading and a readable transcript when the keyboard is open.
      maxBlockSize: overlay ? `min(55%, ${WHATSAPP_REPLY_INSET_MAX}px, max(5rem, 100% - 12rem))` : undefined,
    } : undefined}>
    {note && <WhatsAppReplyStatusBanner
      note={note}
      statusTone={statusTone}
      statusAlert={statusAlert}
      canCheckAction={canCheckAction}
      checking={checking}
      busy={busy}
      zh={zh}
      onCheck={() => { void check(); }}
    />}
    <form noValidate className="app-chat-composer wa-reply-card" data-provider={provider} data-window-closed={windowClosed ? "true" : undefined} data-locked={locked ? "true" : undefined} aria-label={zh ? "傳送 WhatsApp 回覆" : "Send a WhatsApp reply"} onSubmit={e => e.preventDefault()}>
      {(!overlay || recipient) && <WhatsAppReplyRecipientBar
        recipient={recipient}
        group={group}
        hasAnnounceAvailability={Boolean(selection.announceAvailability)}
        availability={availability}
        showCheckingHint={showCheckingHint}
        zh={zh}
      />}
      {!isOfficial && attachment && <WhatsAppReplyAttachmentCard
        attachment={attachment}
        previewUrl={previewUrl}
        badge={attachmentBadge(attachment)}
        canRemove={!busy && !resolvingConfirm && !locked}
        zh={zh}
        onRemove={() => clearAttachment(true)}
      />}
      <div className="wa-reply-input-wrap" data-ghost={assist.suffix ? "" : undefined}>
      {assist.suffix && <div ref={mirror} className="app-chat-box wa-reply-mirror" aria-hidden="true">{text}<span ref={assist.ghost} className="text-assist-ghost">{assist.suffix}</span></div>}
      <textarea ref={input} className="app-chat-box" aria-label={zh ? "回覆" : "Reply"}
        placeholder={replyTextareaPlaceholder({
          zh,
          isAudio,
          text,
          windowClosed,
          overlay,
          availability,
          showCheckingHint,
        })}
        value={text} rows={1} maxLength={4096} readOnly={textareaReadOnly}
        {...assist.inputProps}
        onScroll={e => {
          if (mirror.current) {
            mirror.current.scrollTop = e.currentTarget.scrollTop;
            mirror.current.scrollLeft = e.currentTarget.scrollLeft;
          }
        }}
        onChange={e => {
          assist.edited(e);
          setText(e.target.value);
        }} onKeyDown={e => {
          if (assist.onKey(e, setText)) return;
          if (e.key !== "Enter" || e.shiftKey || e.altKey || e.ctrlKey || e.metaKey || e.nativeEvent.isComposing || e.keyCode === 229) return;
          e.preventDefault();
          if (e.nativeEvent.isTrusted && !e.repeat) void send();
        }} />
      </div>
      {!isOfficial && <input ref={fileInput} type="file" hidden accept={ATTACH_ACCEPT}
        onChange={e => { void pickFile(e.target.files?.[0]); }} />}
      <WhatsAppReplyToolbar
        isOfficial={isOfficial}
        staging={staging}
        readOnly={readOnly}
        hasAttachment={!!attachment}
        canClearDraft={Boolean(text || attachment) && !busy && !resolvingConfirm && !locked && !staging}
        canRetryVerification={Boolean(verification?.retryable)}
        checking={checking}
        sending={sending}
        resolvingConfirm={resolvingConfirm}
        sendLabel={sendLabel}
        sendSpinning={sendSpinning}
        disabled={disabled}
        pointerRef={pointer}
        zh={zh}
        onAttachClick={() => fileInput.current?.click()}
        onClearDraft={() => { setText(""); clearAttachment(true); input.current?.focus(); }}
        onRetryVerification={() => { setRetry({ bound: verification?.bound }); setVerification(undefined); input.current?.focus(); }}
        onSend={() => { void send(); }}
      />
    </form>
  </div>;
}
