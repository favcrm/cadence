import { useCallback, useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import {
  IconCheck,
  IconConnection,
  IconInfo,
  IconLock,
  IconRefresh,
  IconThreads,
  IconWarning,
} from "../../ui/icons";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { encodeQrMatrix, qrSvgPath } from "../settings/qrCode";
import {
  WhatsAppActionUncertainError,
  isWhatsAppSettingsUnsupported,
  markWhatsAppSettingsUnsupported,
  readLinkedWhatsAppStatus,
  readWhatsAppSettings,
  requestLinkedWhatsAppPairingCode,
  resetLinkedConversations,
  runLinkedWhatsAppAction,
  runOfficialWhatsAppAction,
  saveWhatsAppProvider,
  sendLinkedResetCode,
  shouldShowLinkedIdleNudge,
  type LinkedResetOtpChallenge,
  type LinkedWhatsAppFailureReason,
  type LinkedWhatsAppSnapshot,
  type LinkedWhatsAppState,
  type OfficialWhatsAppActionName,
  type OfficialWhatsAppSnapshot,
  type WhatsAppProvider,
  type WhatsAppSettingsSnapshot,
} from "./whatsappSettings";
import WhatsAppAiControlSection, { type WhatsAppSettingsTab } from "./WhatsAppAiControlSection";
import "./whatsappSettings.css";

function isDebugParamEnabled(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return new URLSearchParams(window.location.search).get("debug") === "1";
  } catch {
    return false;
  }
}

function chooseInitialTab(snapshot: WhatsAppSettingsSnapshot): WhatsAppSettingsTab {
  if (snapshot.viewer_role === "owner" && isDebugParamEnabled()) return "debug";
  const linkedConnected =
    snapshot.active_provider === "linked" &&
    snapshot.linked.available &&
    effectiveLinkedState(snapshot.linked) === "connected";
  const officialConnected =
    snapshot.active_provider === "official" &&
    snapshot.official.available &&
    snapshot.official.connected;
  return linkedConnected || officialConnected ? "ai" : "connection";
}

type LinkedConfirmKind = "pause" | "disconnect" | "relink" | "reset_conversations" | null;
type OfficialConfirmKind = "pause" | "disconnect" | null;
type BadgeTone = "ok" | "warn" | "bad" | "accent" | "muted";
type StatusNoticeState = { text: string; actionHref?: string; actionLabel?: string } | null;

function normalizeEpochMs(ts: number): number {
  return ts < 1e12 ? ts * 1000 : ts;
}

function formatCountdown(seconds: number): string {
  const safe = Math.max(0, Math.floor(seconds));
  const m = Math.floor(safe / 60);
  const s = safe % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

function resetSuccessNotice(
  count: number,
  inboxHref: string | null,
  t: (english: string) => string,
): StatusNoticeState {
  const text =
    count === 0
      ? t(
          "Inbox is already empty (0 synced conversations). New messages from your linked phone will appear automatically.",
        )
      : count === 1
        ? t(
            "Cleared 1 Linked WhatsApp conversation. New messages from your linked phone will appear automatically; older phone history won’t be re-imported.",
          )
        : t(
            "Cleared {n} Linked WhatsApp conversations. New messages from your linked phone will appear automatically; older phone history won’t be re-imported.",
          ).replace("{n}", () => String(count));
  return {
    text,
    actionHref: inboxHref ?? undefined,
    actionLabel: inboxHref ? t("Open Inbox") : undefined,
  };
}

function effectiveLinkedState(linked: LinkedWhatsAppSnapshot): LinkedWhatsAppState {
  if (!linked.available) return "idle";
  if (linked.state === "stopped" && linked.has_credentials === false) return "idle";
  return linked.state;
}

function chooseInitialMode(
  snapshot: WhatsAppSettingsSnapshot,
  initialMode: WhatsAppProvider | null | undefined,
): WhatsAppProvider {
  if (initialMode === "linked" || initialMode === "official") return initialMode;
  if (snapshot.active_provider === "linked" || snapshot.active_provider === "official") {
    return snapshot.active_provider;
  }
  if (snapshot.official.available && snapshot.official.connected && (!snapshot.linked.available || !snapshot.linked.connected)) {
    return "official";
  }
  return "linked";
}

function linkedBadgeMeta(
  linked: LinkedWhatsAppSnapshot,
  uncertain: boolean,
): { dot: "ok" | "warn" | "bad" | "muted"; tone: BadgeTone; tileLabel: string; cardLabel: string } {
  if (uncertain) {
    return { dot: "warn", tone: "warn", tileLabel: "Unconfirmed", cardLabel: "Unconfirmed" };
  }
  if (!linked.available) {
    return { dot: "warn", tone: "warn", tileLabel: "Unavailable", cardLabel: "Unavailable" };
  }
  switch (effectiveLinkedState(linked)) {
    case "connected":
      return { dot: "ok", tone: "ok", tileLabel: "Connected", cardLabel: "Connected" };
    case "connecting":
      return { dot: "warn", tone: "warn", tileLabel: "Starting…", cardLabel: "Starting…" };
    case "pairing":
      return { dot: "warn", tone: "accent", tileLabel: "Pairing…", cardLabel: "Waiting to scan" };
    case "stopped":
      return { dot: "warn", tone: "warn", tileLabel: "Paused", cardLabel: "Paused ($0/mo)" };
    case "disconnected":
      return { dot: "warn", tone: "warn", tileLabel: "Reconnecting…", cardLabel: "Reconnecting…" };
    case "reauthorization_required":
      return { dot: "bad", tone: "bad", tileLabel: "Expired", cardLabel: "Session expired" };
    case "not_granted":
      return { dot: "muted", tone: "muted", tileLabel: "Disabled", cardLabel: "Disabled" };
    default:
      return { dot: "muted", tone: "muted", tileLabel: "Not set up", cardLabel: "Not connected" };
  }
}

function officialBadgeMeta(official: OfficialWhatsAppSnapshot): {
  dot: "ok" | "warn" | "bad" | "muted";
  tone: BadgeTone;
  tileLabel: string;
  cardLabel: string;
} {
  if (!official.available) {
    return { dot: "warn", tone: "warn", tileLabel: "Unavailable", cardLabel: "Unavailable" };
  }
  if (official.paused) {
    return { dot: "warn", tone: "warn", tileLabel: "Paused", cardLabel: "Paused" };
  }
  if (official.connected) {
    return { dot: "ok", tone: "ok", tileLabel: "Connected", cardLabel: "Connected" };
  }
  if (official.binding_status === "active") {
    return { dot: "warn", tone: "warn", tileLabel: "Pending setup", cardLabel: "Pending setup" };
  }
  return { dot: "muted", tone: "muted", tileLabel: "Not set up", cardLabel: "Not connected" };
}

function formatError(err: unknown, t: (english: string) => string, fallback: string): string {
  if (err instanceof ApiError) {
    switch (err.code) {
      case "owner_required":
        return t("Only a workspace owner may change WhatsApp settings.");
      case "revision_conflict":
        return t("Settings changed elsewhere. Reloaded the latest status — please try again.");
      case "not_granted":
        return t("Linked device pairing is not enabled for this workspace.");
      case "door_disabled":
        return t("Official WhatsApp is currently disabled for this workspace.");
      case "favcrm_not_bound":
        return t("Connect your FavCRM workspace first before linking a Business number.");
      case "grant_revoked":
        return t("The FavCRM authorization was revoked. Reconnect via FavCRM.");
      case "module_disabled":
        return t("WhatsApp is not enabled on this FavCRM company.");
      case "otp_invalid":
        return t("That 6-digit code did not match. Check your email and try again.");
      case "challenge_expired":
        return t("Verification code expired. Send a new 6-digit code.");
      case "challenge_invalid":
        return t("Verification challenge expired or missing. Send a new 6-digit code.");
      case "too_many_attempts":
        return t("Too many incorrect codes. Send a new 6-digit code.");
      case "rate_limited":
        return t("Please wait a minute before requesting another 6-digit code.");
      case "email_delivery_unavailable":
        return t("Could not send verification email. Try again shortly.");
      case "board_session_required":
        return t("Sign in again before resetting conversations.");
      default:
        return err.message || t(fallback);
    }
  }
  if (err instanceof Error && err.message) return err.message;
  return t(fallback);
}

function linkedFailureHint(
  reason: LinkedWhatsAppFailureReason | null | undefined,
  t: (english: string) => string,
): string | null {
  switch (reason) {
    case "pair_error":
      return t("WhatsApp rejected the pairing attempt. Generating a fresh QR code…");
    case "qr_timeout":
      return t("QR code timed out waiting for scan. Refresh or generate a new QR code.");
    case "rate_limited":
      return t("WhatsApp temporarily rate-limited pairing. Retrying automatically…");
    case "client_outdated":
      return t("WhatsApp requested a client version refresh. Retrying automatically…");
    case "no_multidevice":
      return t("Enable Linked Devices in WhatsApp on your phone and scan again.");
    default:
      return null;
  }
}

/**
 * Host-owned WhatsApp Business connection settings (`CAD-2718`).
 * Renders outside the sandboxed WABA iframe so pairing QR payloads and
 * privileged lifecycle controls stay strictly in Cadence's trusted host origin.
 */
export default function WhatsAppSettingsPanel({
  installId,
  initialMode = null,
  inboxHref = null,
  onUnsupported,
  onSettingsChanged,
  onOpenSetupChat,
}: {
  installId: string;
  initialMode?: WhatsAppProvider | null;
  inboxHref?: string | null;
  onUnsupported: () => void;
  onSettingsChanged?: () => void;
  onOpenSetupChat?: (prompt?: string) => void;
}) {
  const t = useTranslate();
  const titleId = useId();
  const cardHeadingId = useId();
  const dangerHeadingId = useId();

  const [snapshot, setSnapshot] = useState<WhatsAppSettingsSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [focusedMode, setFocusedMode] = useState<WhatsAppProvider>(initialMode ?? "linked");
  const modeInitializedRef = useRef(false);
  const [activeTab, setActiveTab] = useState<WhatsAppSettingsTab>(() =>
    isDebugParamEnabled() ? "debug" : "ai",
  );
  const tabInitializedRef = useRef(false);
  const [dangerOpen, setDangerOpen] = useState(false);

  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [statusNotice, setStatusNotice] = useState<StatusNoticeState>(null);
  const [linkedUncertain, setLinkedUncertain] = useState(false);
  const [officialUncertain, setOfficialUncertain] = useState(false);
  const [linkedConfirm, setLinkedConfirm] = useState<LinkedConfirmKind>(null);
  const [officialConfirm, setOfficialConfirm] = useState<OfficialConfirmKind>(null);
  const [nudgeDismissed, setNudgeDismissed] = useState(false);
  const [officialAuthUrl, setOfficialAuthUrl] = useState<string | null>(null);
  const [pollErrorCount, setPollErrorCount] = useState(0);
  const [justScanned, setJustScanned] = useState(false);
  const [resetChallenge, setResetChallenge] = useState<LinkedResetOtpChallenge | null>(null);
  const [resetOtpCode, setResetOtpCode] = useState("");
  const [resetOtpError, setResetOtpError] = useState<string | null>(null);
  const [resetResendUntilMs, setResetResendUntilMs] = useState(0);
  const [otpNowMs, setOtpNowMs] = useState(() => Date.now());
  const resetOtpInputRef = useRef<HTMLInputElement | null>(null);
  const pendingOtpRefocusRef = useRef(false);
  const [pairMethod, setPairMethod] = useState<"code" | "qr">(() =>
    typeof window !== "undefined" && window.innerWidth < 640 ? "code" : "qr",
  );
  const [pairPhone, setPairPhone] = useState("");
  const [pairError, setPairError] = useState<string | null>(null);
  const [copiedPairCode, setCopiedPairCode] = useState(false);

  useEffect(() => {
    if (!copiedPairCode) return;
    const timer = window.setTimeout(() => setCopiedPairCode(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedPairCode]);

  const unsupportedRef = useRef(onUnsupported);
  unsupportedRef.current = onUnsupported;
  const changedRef = useRef(onSettingsChanged);
  changedRef.current = onSettingsChanged;
  const requestSeq = useRef(0);
  const inFlightPollRef = useRef(false);
  const snapshotRef = useRef<WhatsAppSettingsSnapshot | null>(null);
  snapshotRef.current = snapshot;
  const prevLinkedStateRef = useRef<LinkedWhatsAppState | null>(null);
  const lastInitialMode = useRef<WhatsAppProvider | null | undefined>(initialMode);
  const linkedRadioRef = useRef<HTMLButtonElement | null>(null);
  const officialRadioRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    modeInitializedRef.current = false;
    tabInitializedRef.current = false;
    setDangerOpen(false);
    setSnapshot(null);
    setLoading(true);
    setLoadError(null);
    setActionError(null);
    setStatusNotice(null);
    setLinkedUncertain(false);
    setOfficialUncertain(false);
    setLinkedConfirm(null);
    setOfficialConfirm(null);
    setNudgeDismissed(false);
    setOfficialAuthUrl(null);
    setPollErrorCount(0);
    setJustScanned(false);
    setResetChallenge(null);
    setResetOtpCode("");
    setResetOtpError(null);
    setResetResendUntilMs(0);
    pendingOtpRefocusRef.current = false;
    prevLinkedStateRef.current = null;
  }, [installId]);

  useEffect(() => {
    if (lastInitialMode.current !== initialMode) {
      lastInitialMode.current = initialMode;
      if (initialMode === "linked" || initialMode === "official") {
        setFocusedMode(initialMode);
        modeInitializedRef.current = true;
      }
    }
  }, [initialMode]);

  const loadSnapshot = useCallback(
    async (opts?: { silent?: boolean; signal?: AbortSignal }) => {
      const seq = ++requestSeq.current;
      if (!opts?.silent) setLoading(true);
      try {
        const next = await readWhatsAppSettings(installId, opts?.signal);
        if (opts?.signal?.aborted || requestSeq.current !== seq) return null;
        setSnapshot(next);
        setLoadError(null);
        setLoading(false);
        if (prevLinkedStateRef.current === null && next.linked.available) {
          prevLinkedStateRef.current = effectiveLinkedState(next.linked);
        }
        if (!modeInitializedRef.current) {
          modeInitializedRef.current = true;
          setFocusedMode(chooseInitialMode(next, initialMode));
        }
        if (!tabInitializedRef.current) {
          tabInitializedRef.current = true;
          setActiveTab(chooseInitialTab(next));
        }
        return next;
      } catch (err) {
        if (opts?.signal?.aborted || requestSeq.current !== seq) return null;
        if (err instanceof DOMException && err.name === "AbortError") return null;
        if (isWhatsAppSettingsUnsupported(err)) {
          markWhatsAppSettingsUnsupported(installId);
          unsupportedRef.current();
          return null;
        }
        if (!opts?.silent) {
          setLoadError(formatError(err, t, "Could not load WhatsApp settings."));
          setLoading(false);
        }
        return null;
      }
    },
    [installId, initialMode, t],
  );

  useEffect(() => {
    const controller = new AbortController();
    void loadSnapshot({ signal: controller.signal });
    return () => controller.abort();
  }, [loadSnapshot]);

  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const outcome = params.get("aos_connect");
    if (!outcome) return;
    const cleaned = new URL(window.location.href);
    cleaned.searchParams.delete("aos_connect");
    const nextUrl = `${cleaned.pathname}${cleaned.searchParams.toString() ? `?${cleaned.searchParams.toString()}` : ""}${cleaned.hash}`;
    window.history.replaceState(null, "", nextUrl);

    modeInitializedRef.current = true;
    setFocusedMode("official");
    tabInitializedRef.current = true;
    setActiveTab("connection");
    setOfficialAuthUrl(null);
    if (outcome === "connected") {
      setActionError(null);
      setStatusNotice({ text: t("Official WhatsApp connected.") });
      void loadSnapshot({ silent: true });
      changedRef.current?.();
    } else if (outcome === "linked_needs_number") {
      setActionError(null);
      setStatusNotice({
        text: t("FavCRM workspace linked. Finish setting up your WhatsApp number in FavCRM."),
      });
      void loadSnapshot({ silent: true });
      changedRef.current?.();
    } else if (outcome === "cancelled") {
      setActionError(null);
      setStatusNotice({ text: t("FavCRM connection was cancelled.") });
    } else if (outcome === "failed") {
      setStatusNotice(null);
      setActionError(t("Could not complete FavCRM connection. Please try again."));
    }
  }, [loadSnapshot, t]);

  const applyLinkedUpdate = useCallback(
    (nextLinked: LinkedWhatsAppSnapshot) => {
      const prevState = prevLinkedStateRef.current;
      const nextState = nextLinked.available ? effectiveLinkedState(nextLinked) : null;
      if (nextState !== null) {
        if (nextLinked.available && nextLinked.pairing_code) {
          setPairMethod("code");
        }
        if (prevState === "pairing" && nextState === "connecting") {
          setJustScanned(true);
        } else if (nextState === "pairing" || nextState === "connected" || nextState === "idle" || nextState === "stopped") {
          setJustScanned(false);
        }
        if ((prevState === "pairing" || prevState === "connecting") && nextState === "connected") {
          setStatusNotice({ text: t("WhatsApp device linked!") });
          changedRef.current?.();
          const current = snapshotRef.current;
          if (current?.viewer_role === "owner" && current.active_provider === null) {
            void saveWhatsAppProvider(installId, "linked", current.settings_revision)
              .then((saved) => {
                setSnapshot((prev) =>
                  prev
                    ? {
                        ...prev,
                        active_provider: saved.active_provider,
                        reply_mode: saved.reply_mode,
                        settings_revision: saved.settings_revision,
                      }
                    : prev,
                );
                changedRef.current?.();
              })
              .catch(() => {
                // Non-fatal: user can still select Linked device manually.
              });
          }
        }
        prevLinkedStateRef.current = nextState;
      }
      setSnapshot((prev) => (prev ? { ...prev, linked: nextLinked } : prev));
    },
    [installId, t],
  );

  // Visible-tab background polling while pairing/connecting (3s), uncertain (5s), or connected (15s).
  const linkedStateForPoll =
    focusedMode === "linked" && snapshot?.linked.available
      ? linkedUncertain
        ? "uncertain"
        : effectiveLinkedState(snapshot.linked)
      : null;

  useEffect(() => {
    if (!linkedStateForPoll) return;
    const fast =
      linkedStateForPoll === "connecting" ||
      linkedStateForPoll === "pairing" ||
      linkedStateForPoll === "disconnected";
    const intervalMs = fast
      ? 3_000
      : linkedStateForPoll === "uncertain"
        ? 5_000
        : linkedStateForPoll === "connected"
          ? 15_000
          : 0;
    if (!intervalMs) return;

    const controller = new AbortController();
    const tick = async () => {
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      if (busyAction !== null || inFlightPollRef.current) return;
      inFlightPollRef.current = true;
      try {
        const res = await readLinkedWhatsAppStatus(installId, controller.signal);
        if (controller.signal.aborted) return;
        setPollErrorCount(0);
        setLinkedUncertain(false);
        applyLinkedUpdate(res.linked);
      } catch (err) {
        if (controller.signal.aborted) return;
        if (err instanceof DOMException && err.name === "AbortError") return;
        setPollErrorCount((n) => n + 1);
      } finally {
        inFlightPollRef.current = false;
      }
    };

    const timer = window.setInterval(() => {
      void tick();
    }, intervalMs);
    const onVisibility = () => {
      if (document.visibilityState === "visible") void tick();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      controller.abort();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [applyLinkedUpdate, busyAction, installId, linkedStateForPoll]);

  useEffect(() => {
    if (!resetChallenge) return;
    setOtpNowMs(Date.now());
    const timer = window.setInterval(() => setOtpNowMs(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [resetChallenge]);

  useEffect(() => {
    if (!resetChallenge) return;
    resetOtpInputRef.current?.focus();
  }, [resetChallenge?.challenge_id]);

  useEffect(() => {
    if (busyAction !== null || !resetChallenge || !pendingOtpRefocusRef.current) return;
    pendingOtpRefocusRef.current = false;
    const input = resetOtpInputRef.current;
    if (input && !input.disabled) {
      input.focus();
      input.select();
    }
  }, [busyAction, resetChallenge, resetOtpError]);

  useEffect(() => {
    if (!linkedConfirm && !officialConfirm) return;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || busyAction !== null) return;
      event.preventDefault();
      setLinkedConfirm(null);
      setOfficialConfirm(null);
      setResetChallenge(null);
      setResetOtpCode("");
      setResetOtpError(null);
      setResetResendUntilMs(0);
      pendingOtpRefocusRef.current = false;
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [linkedConfirm, officialConfirm, busyAction]);

  useEffect(() => {
    if (!officialAuthUrl) return;
    let expectedOrigin: string | null = null;
    try {
      expectedOrigin = new URL(officialAuthUrl).origin;
    } catch {
      expectedOrigin = null;
    }
    const refreshFromPopup = async () => {
      const fresh = await loadSnapshot({ silent: true });
      if (fresh?.official.available && fresh.official.connected) {
        setOfficialAuthUrl(null);
        setStatusNotice({ text: t("Official WhatsApp connected.") });
        changedRef.current?.();
      }
    };
    const onMessage = (event: MessageEvent) => {
      if (!expectedOrigin || event.origin !== expectedOrigin) return;
      const data = event.data as { type?: unknown } | null;
      if (data && typeof data === "object" && data.type === "favcrm:whatsapp-connected") {
        void refreshFromPopup();
      }
    };
    const onFocus = () => {
      void refreshFromPopup();
    };
    window.addEventListener("message", onMessage);
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("message", onMessage);
      window.removeEventListener("focus", onFocus);
    };
  }, [officialAuthUrl, loadSnapshot, t]);

  const handleSelectMode = async (mode: WhatsAppProvider) => {
    if (!snapshot || busyAction !== null) return;
    setFocusedMode(mode);
    setActionError(null);
    setStatusNotice(null);
    setLinkedConfirm(null);
    setOfficialConfirm(null);
    setResetChallenge(null);
    setResetOtpCode("");
    setResetOtpError(null);
    setResetResendUntilMs(0);
    pendingOtpRefocusRef.current = false;

    if (snapshot.viewer_role !== "owner" || snapshot.active_provider === mode) return;

    setBusyAction(`provider:${mode}`);
    try {
      const saved = await saveWhatsAppProvider(installId, mode, snapshot.settings_revision);
      setSnapshot((prev) =>
        prev
          ? {
              ...prev,
              active_provider: saved.active_provider,
              reply_mode: saved.reply_mode,
              settings_revision: saved.settings_revision,
            }
          : prev,
      );
      setStatusNotice({
        text:
          saved.active_provider === "official"
            ? t("Active mode switched to Official API.")
            : t("Active mode switched to Linked device."),
      });
      changedRef.current?.();
    } catch (err) {
      if (err instanceof ApiError && err.code === "revision_conflict") {
        await loadSnapshot({ silent: true });
      }
      setActionError(formatError(err, t, "Could not switch WhatsApp mode."));
    } finally {
      setBusyAction(null);
    }
  };

  const handleModeKeyDown = (event: KeyboardEvent<HTMLButtonElement>, current: WhatsAppProvider) => {
    if (!snapshot || snapshot.viewer_role !== "owner" || busyAction !== null) return;
    let next: WhatsAppProvider | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown" || event.key === "ArrowLeft" || event.key === "ArrowUp") {
      next = current === "linked" ? "official" : "linked";
    } else if (event.key === "Home") {
      next = "linked";
    } else if (event.key === "End") {
      next = "official";
    }
    if (!next) return;
    event.preventDefault();
    (next === "linked" ? linkedRadioRef : officialRadioRef).current?.focus();
    void handleSelectMode(next);
  };

  const handleLinkedMutation = async (action: "start" | "stop" | "reset", notice?: string) => {
    if (!snapshot || snapshot.viewer_role !== "owner") return;
    setBusyAction(`linked:${action}`);
    setActionError(null);
    setPairError(null);
    setStatusNotice(null);
    try {
      const nextLinked = await runLinkedWhatsAppAction(installId, action);
      setLinkedUncertain(false);
      setLinkedConfirm(null);
      setPollErrorCount(0);
      if (action === "reset" || action === "start") setJustScanned(false);
      applyLinkedUpdate(nextLinked);
      if (notice) setStatusNotice({ text: notice });
      changedRef.current?.();
    } catch (err) {
      if (err instanceof WhatsAppActionUncertainError) {
        setLinkedUncertain(true);
        setLinkedConfirm(null);
      } else {
        setActionError(formatError(err, t, "Could not update Linked WhatsApp device."));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleRequestPairCode = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!snapshot || snapshot.viewer_role !== "owner") return;
    setBusyAction("linked:pair-code");
    setActionError(null);
    setPairError(null);
    setCopiedPairCode(false);
    setStatusNotice(null);
    try {
      const nextLinked = await requestLinkedWhatsAppPairingCode(installId, pairPhone);
      setLinkedUncertain(false);
      setLinkedConfirm(null);
      setPollErrorCount(0);
      setJustScanned(false);
      setPairMethod("code");
      applyLinkedUpdate(nextLinked);
      changedRef.current?.();
    } catch (err) {
      if (err instanceof WhatsAppActionUncertainError) {
        setLinkedUncertain(true);
      } else {
        setPairError(formatError(err, t, "Could not generate WhatsApp pairing code."));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleLinkedRelink = async () => {
    if (!snapshot || snapshot.viewer_role !== "owner") return;
    setBusyAction("linked:relink");
    setActionError(null);
    setStatusNotice(null);
    try {
      await runLinkedWhatsAppAction(installId, "reset");
      const started = await runLinkedWhatsAppAction(installId, "start");
      setLinkedUncertain(false);
      setLinkedConfirm(null);
      setPollErrorCount(0);
      setJustScanned(false);
      applyLinkedUpdate(started);
      changedRef.current?.();
    } catch (err) {
      if (err instanceof WhatsAppActionUncertainError) {
        setLinkedUncertain(true);
        setLinkedConfirm(null);
      } else {
        setActionError(formatError(err, t, "Could not update Linked WhatsApp device."));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const closeResetConversationsConfirm = () => {
    setLinkedConfirm(null);
    setResetChallenge(null);
    setResetOtpCode("");
    setResetOtpError(null);
    setResetResendUntilMs(0);
    pendingOtpRefocusRef.current = false;
  };

  const handleSendResetCode = async () => {
    if (!snapshot || snapshot.viewer_role !== "owner") return;
    pendingOtpRefocusRef.current = false;
    setBusyAction("linked:reset_otp");
    setResetOtpError(null);
    setActionError(null);
    try {
      const challenge = await sendLinkedResetCode();
      const sentAt = Date.now();
      setOtpNowMs(sentAt);
      setResetResendUntilMs(sentAt + 30_000);
      setResetChallenge(challenge);
      setResetOtpCode("");
    } catch (err) {
      setResetOtpError(formatError(err, t, "Could not send verification code."));
    } finally {
      setBusyAction(null);
    }
  };

  const handleConfirmResetConversations = async () => {
    if (!snapshot || snapshot.viewer_role !== "owner" || !resetChallenge) return;
    const trimmed = resetOtpCode.trim();
    if (!/^\d{6}$/.test(trimmed)) {
      setResetOtpError(t("Enter the 6-digit verification code."));
      return;
    }
    pendingOtpRefocusRef.current = false;
    setBusyAction("linked:reset_conversations");
    setResetOtpError(null);
    setActionError(null);
    setStatusNotice(null);
    try {
      const result = await resetLinkedConversations(installId, {
        challengeId: resetChallenge.challenge_id,
        code: trimmed,
      });
      closeResetConversationsConfirm();
      setStatusNotice(resetSuccessNotice(result.cleared_conversations, inboxHref, t));
      changedRef.current?.();
    } catch (err) {
      pendingOtpRefocusRef.current = true;
      if (err instanceof WhatsAppActionUncertainError) {
        setResetOtpError(
          t("The request timed out before confirmation. Reload Inbox before trying again."),
        );
      } else {
        setResetOtpError(formatError(err, t, "Could not reset Linked WhatsApp conversations."));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleOfficialMutation = async (action: OfficialWhatsAppActionName, notice?: string) => {
    if (!snapshot || snapshot.viewer_role !== "owner") return;
    setBusyAction(`official:${action}`);
    setActionError(null);
    setStatusNotice(null);
    if (action === "connect") setOfficialAuthUrl(null);
    try {
      let returnTo: string | undefined;
      if (action === "connect") {
        const cleaned = new URL(window.location.href);
        cleaned.searchParams.delete("aos_connect");
        returnTo = cleaned.toString();
      }
      const result = await runOfficialWhatsAppAction(
        installId,
        action,
        returnTo ? { returnTo } : undefined,
      );
      setOfficialUncertain(false);
      setOfficialConfirm(null);
      if (action === "connect" && result.connect?.url) {
        setOfficialAuthUrl(result.connect.url);
        setStatusNotice({ text: t("Redirecting to FavCRM…") });
        window.location.assign(result.connect.url);
      } else if (result.official) {
        if (action === "disconnect") {
          if (!result.disconnected) {
            setSnapshot((prev) => (prev ? { ...prev, official: result.official! } : prev));
            setActionError(t("Could not disconnect Official WhatsApp connection."));
            return;
          }
          setSnapshot((prev) => (prev ? { ...prev, official: result.official! } : prev));
          if (!result.favcrm_revoked) {
            setActionError(
              t("Workspace unlinked locally, but upstream FavCRM revocation could not be confirmed."),
            );
            return;
          }
          if (notice) setStatusNotice({ text: notice });
        } else {
          setSnapshot((prev) => (prev ? { ...prev, official: result.official! } : prev));
          if (notice) setStatusNotice({ text: notice });
        }
      }
      changedRef.current?.();
    } catch (err) {
      if (err instanceof WhatsAppActionUncertainError) {
        setOfficialUncertain(true);
        setOfficialConfirm(null);
      } else {
        setActionError(formatError(err, t, "Could not update Official WhatsApp connection."));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleRecheck = async () => {
    setBusyAction("recheck");
    setActionError(null);
    try {
      if (focusedMode === "linked" && snapshot) {
        const fresh = await readLinkedWhatsAppStatus(installId);
        setPollErrorCount(0);
        setLinkedUncertain(false);
        applyLinkedUpdate(fresh.linked);
        setStatusNotice({ text: t("Connection status refreshed.") });
      } else {
        const fresh = await loadSnapshot({ silent: true });
        if (fresh) {
          setLinkedUncertain(false);
          setOfficialUncertain(false);
          setStatusNotice({ text: t("Connection status refreshed.") });
        }
      }
    } catch (err) {
      setActionError(formatError(err, t, "Could not load Linked WhatsApp status."));
    } finally {
      setBusyAction(null);
    }
  };

  if (loading && !snapshot) {
    return (
      <main className="wa-settings" aria-labelledby={titleId}>
        <div className="wa-head">
          <div className="wa-head-copy">
            <h1 id={titleId}>{t("WhatsApp connection")}</h1>
            <p className="wa-lead">{t("Loading WhatsApp settings…")}</p>
          </div>
        </div>
        <div className="wa-status-box" role="status">
          <span className="wa-spinner" aria-hidden="true" />
          <div>
            <strong>{t("Checking connection status…")}</strong>
            <p>{t("Reading saved settings and device state from this board.")}</p>
          </div>
        </div>
      </main>
    );
  }

  if (loadError && !snapshot) {
    return (
      <main className="wa-settings" aria-labelledby={titleId}>
        <div className="wa-head">
          <div className="wa-head-copy">
            <h1 id={titleId}>{t("WhatsApp connection")}</h1>
          </div>
        </div>
        <div className="wa-notice fail" role="alert">
          <div className="wa-notice-body">
            <IconWarning size={15} />
            <div>
              <strong>{t("Could not load WhatsApp settings")}</strong>
              <p>{loadError}</p>
            </div>
          </div>
          <Button size="sm" onClick={() => void loadSnapshot()}>
            {t("Retry")}
          </Button>
        </div>
      </main>
    );
  }

  if (!snapshot) return null;

  const isOwner = snapshot.viewer_role === "owner";
  const linkedMeta = linkedBadgeMeta(snapshot.linked, linkedUncertain);
  const officialMeta = officialBadgeMeta(snapshot.official);
  const showIdleNudge = shouldShowLinkedIdleNudge(snapshot, focusedMode, nudgeDismissed || linkedUncertain);
  const busy = busyAction !== null;
  const visibleTab: WhatsAppSettingsTab = !isOwner && activeTab === "debug" ? "ai" : activeTab;

  const activeChannelMeta =
    snapshot.active_provider === "official"
      ? { label: t("Official"), status: t(officialMeta.tileLabel), tone: officialMeta.tone, dot: officialMeta.dot }
      : { label: t("Linked"), status: t(linkedMeta.tileLabel), tone: linkedMeta.tone, dot: linkedMeta.dot };

  const qrString =
    isOwner &&
    snapshot.linked.available &&
    snapshot.linked.granted &&
    snapshot.linked.state === "pairing"
      ? snapshot.linked.qr
      : null;
  const qrMatrix = qrString ? encodeQrMatrix(qrString, { ecLevel: "L" }) : null;
  const effectiveState = effectiveLinkedState(snapshot.linked);
  const pairingCodeValue =
    isOwner &&
    snapshot.linked.available &&
    snapshot.linked.granted &&
    snapshot.linked.state === "pairing" &&
    snapshot.linked.pairing_code
      ? snapshot.linked.pairing_code
      : null;
  const renderPairMethodSection = () => {
    if (!isOwner) return null;
    return (
      <div className="wa-pair-method-wrap">
        <div className="wa-pair-tabs" role="tablist" aria-label={t("WhatsApp pairing method")}>
          <button
            type="button"
            role="tab"
            aria-selected={pairMethod === "code"}
            className={pairMethod === "code" ? "wa-pair-tab is-active" : "wa-pair-tab"}
            onClick={() => setPairMethod("code")}
          >
            {t("Phone number code (mobile best)")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={pairMethod === "qr"}
            className={pairMethod === "qr" ? "wa-pair-tab is-active" : "wa-pair-tab"}
            onClick={() => setPairMethod("qr")}
          >
            {t("QR code (desktop scan)")}
          </button>
        </div>
        {pairMethod === "code" ? (
          <div className="wa-pair-code-panel">
            <form noValidate className="wa-pair-form" onSubmit={(e) => void handleRequestPairCode(e)}>
              <input
                type="tel"
                className="wa-pair-input"
                value={pairPhone}
                onChange={(event) => setPairPhone(event.target.value)}
                placeholder="+852 9123 4567"
                aria-label={t("WhatsApp phone number")}
                disabled={busy}
              />
              <Button
                type="submit"
                variant="primary"
                loading={busyAction === "linked:pair-code"}
                disabled={busy}
              >
                {t("Get 8-digit code")}
              </Button>
            </form>
            {pairError ? (
              <div className="wa-notice bad" role="alert">
                <div className="wa-notice-body">
                  <IconWarning size={14} />
                  <div>
                    <p>{pairError}</p>
                  </div>
                </div>
              </div>
            ) : null}
            {pairingCodeValue ? (
              <div className="wa-pair-code-box" role="status">
                <div className="wa-pair-code-row">
                  <code className="wa-pair-code-val">{pairingCodeValue}</code>
                  <Button
                    size="sm"
                    onClick={() => {
                      if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
                        return;
                      }
                      void navigator.clipboard.writeText(pairingCodeValue).then(
                        () => setCopiedPairCode(true),
                        () => setCopiedPairCode(false),
                      );
                    }}
                  >
                    {copiedPairCode ? t("Copied") : t("Copy code")}
                  </Button>
                </div>
                <ol className="wa-pair-steps">
                  <li>{t("Open WhatsApp → Settings → Linked Devices → Link a Device.")}</li>
                  <li>{t("Tap 'Link with phone number instead' at the bottom.")}</li>
                  <li>{t("Enter the 8-digit code above to finish linking.")}</li>
                </ol>
              </div>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  };
  const failureHint =
    isOwner && snapshot.linked.available
      ? linkedFailureHint(snapshot.linked.last_failure_reason, t)
      : null;

  const showLinkedDangerZone =
    focusedMode === "linked" &&
    isOwner &&
    !linkedUncertain &&
    snapshot.linked.available &&
    snapshot.linked.granted &&
    (effectiveState === "connected" ||
      effectiveState === "stopped" ||
      effectiveState === "disconnected" ||
      effectiveState === "reauthorization_required");
  const effectiveDangerOpen =
    dangerOpen ||
    linkedConfirm === "reset_conversations" ||
    linkedConfirm === "disconnect" ||
    resetChallenge !== null;
  const otpRemainingSec = resetChallenge
    ? Math.max(0, Math.ceil((normalizeEpochMs(resetChallenge.expires_at) - otpNowMs) / 1000))
    : 0;
  const otpExpired = Boolean(resetChallenge) && otpRemainingSec <= 0;
  const resendCooldownSec =
    resetResendUntilMs > 0 ? Math.max(0, Math.ceil((resetResendUntilMs - otpNowMs) / 1000)) : 0;

  return (
    <main className="wa-settings" aria-labelledby={titleId}>
      <header className="wa-head">
        <div className="wa-head-copy">
          <div className="wa-head-title-row">
            <h1 id={titleId}>{t("WhatsApp Settings")}</h1>
            <span className={`wa-badge ${activeChannelMeta.tone}`}>
              <span className={`wa-dot ${activeChannelMeta.dot}`} aria-hidden="true" />
              {activeChannelMeta.label} · {activeChannelMeta.status}
            </span>
          </div>
          <p className="wa-lead">
            {t("Configure your WhatsApp CS Agent, channel connection, and safety rules.")}
          </p>
        </div>
        {inboxHref ? (
          <Link href={inboxHref} className="btn btn-sm">
            ← {t("Back to Inbox")}
          </Link>
        ) : null}
      </header>

      <div className="wa-tabs" role="tablist" aria-label={t("WhatsApp Settings sections")}>
        {(
          [
            { id: "ai", label: t("AI Agent") },
            { id: "connection", label: t("Connection") },
            ...(isOwner ? [{ id: "debug" as const, label: t("Debug") }] : []),
          ] as ReadonlyArray<{ id: WhatsAppSettingsTab; label: string }>
        ).map((tab) => (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={visibleTab === tab.id}
            className="wa-tab-btn"
            onClick={() => setActiveTab(tab.id)}
          >
            {tab.label}
          </button>
        ))}
      </div>

      {visibleTab === "connection" ? (
        <>

      <div
        className="wa-mode-picker"
        role="radiogroup"
        aria-label={t("Connection mode")}
      >
        <button
          ref={linkedRadioRef}
          type="button"
          className="wa-mode-tile"
          role="radio"
          aria-checked={focusedMode === "linked"}
          tabIndex={focusedMode === "linked" ? 0 : -1}
          disabled={!isOwner}
          aria-disabled={busy || undefined}
          onClick={() => void handleSelectMode("linked")}
          onKeyDown={(e) => handleModeKeyDown(e, "linked")}
        >
          <div className="wa-mode-tile-top">
            <span className="wa-mode-tile-title">
              <IconThreads size={15} />
              <span>{t("Linked device")}</span>
            </span>
            <span className="wa-mode-tile-status">
              <span className={`wa-dot ${linkedMeta.dot}`} aria-hidden="true" />
              <span>{t(linkedMeta.tileLabel)}</span>
            </span>
          </div>
          <p>{t("Scan a QR code from your WhatsApp app")}</p>
        </button>

        <button
          ref={officialRadioRef}
          type="button"
          className="wa-mode-tile"
          role="radio"
          aria-checked={focusedMode === "official"}
          tabIndex={focusedMode === "official" ? 0 : -1}
          disabled={!isOwner}
          aria-disabled={busy || undefined}
          onClick={() => void handleSelectMode("official")}
          onKeyDown={(e) => handleModeKeyDown(e, "official")}
        >
          <div className="wa-mode-tile-top">
            <span className="wa-mode-tile-title">
              <IconConnection size={15} />
              <span>{t("Official API")}</span>
            </span>
            <span className="wa-mode-tile-status">
              <span className={`wa-dot ${officialMeta.dot}`} aria-hidden="true" />
              <span>{t(officialMeta.tileLabel)}</span>
            </span>
          </div>
          <p>{t("Meta Business number via FavCRM · Templates & Broadcasts")}</p>
        </button>
      </div>

      {showIdleNudge ? (
        <div className="wa-cost-nudge" role="status">
          <span className="wa-cost-nudge-text">
            <IconInfo size={15} className="wa-cost-nudge-icon" />
            <span>
              {t(
                "Your Linked device is still running in the background. Pause it to avoid idle charges ($0/mo).",
              )}
            </span>
          </span>
          <span className="wa-cost-nudge-actions">
            <Button
              size="sm"
              loading={busyAction === "linked:stop"}
              disabled={busy}
              onClick={() =>
                void handleLinkedMutation("stop", t("Linked device paused ($0/mo)."))
              }
            >
              {t("Pause Linked device")}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => setNudgeDismissed(true)}
            >
              {t("Dismiss")}
            </Button>
          </span>
        </div>
      ) : null}

      {actionError ? (
        <div className="wa-notice fail" role="alert">
          <div className="wa-notice-body">
            <IconWarning size={15} />
            <div>
              <strong>{t("Action failed")}</strong>
              <p>{actionError}</p>
            </div>
          </div>
          <Button size="sm" variant="ghost" onClick={() => setActionError(null)}>
            {t("Dismiss")}
          </Button>
        </div>
      ) : null}

      {statusNotice ? (
        <div className="wa-notice" role="status">
          <div className="wa-notice-body">
            <IconCheck size={15} />
            <div>
              <p>{statusNotice.text}</p>
            </div>
          </div>
          {statusNotice.actionHref && statusNotice.actionLabel ? (
            <Link className="btn btn-sm" href={statusNotice.actionHref}>
              {statusNotice.actionLabel} →
            </Link>
          ) : null}
        </div>
      ) : null}

      {focusedMode === "linked" ? (
        <>
        <section className="wa-conn-card" aria-labelledby={cardHeadingId}>
          <div className="wa-conn-head">
            <div className="wa-conn-identity">
              <span className="wa-section-icon" aria-hidden="true">
                <IconThreads size={18} />
              </span>
              <div className="wa-conn-identity-text">
                <h2 id={cardHeadingId}>{t("Linked device")}</h2>
                <p>{t("Direct WhatsApp Web pairing managed by this workspace.")}</p>
              </div>
            </div>
            <div className="wa-conn-head-right">
              <span className={`wa-badge ${linkedMeta.tone}`}>
                <span className={`wa-dot ${linkedMeta.dot}`} aria-hidden="true" />
                {t(linkedMeta.cardLabel)}
              </span>
              {isOwner &&
              !linkedUncertain &&
              !linkedConfirm &&
              snapshot.linked.available &&
              ["connected", "disconnected", "connecting"].includes(snapshot.linked.state) ? (
                <Button
                  size="sm"
                  variant="ghost"
                  icon={<IconRefresh size={13} />}
                  aria-label={t("Refresh")}
                  disabled={busy}
                  onClick={() => void handleRecheck()}
                />
              ) : null}
            </div>
          </div>

          {linkedUncertain ? (
            <>
              <div className="wa-notice warn" role="alert">
                <div className="wa-notice-body">
                  <IconWarning size={15} />
                  <div>
                    <strong>{t("Couldn’t confirm the latest status")}</strong>
                    <p>
                      {t(
                        "The request timed out before confirming whether anything changed. Check status before trying again.",
                      )}
                    </p>
                  </div>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      icon={<IconRefresh size={13} />}
                      loading={busyAction === "recheck"}
                      disabled={busy}
                      onClick={() => void handleRecheck()}
                    >
                      {t("Check status")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : isOwner && linkedConfirm === "pause" ? (
            <div
              className="wa-inline-confirm warn"
              role="region"
              aria-label={t("Pause Linked device?")}
            >
              <strong>{t("Pause Linked device?")}</strong>
              <p>
                {t(
                  "Stops background hosting ($0/mo). Your WhatsApp phone stays linked—resume anytime without scanning a QR code.",
                )}
              </p>
              <div className="wa-actions-row">
                <Button
                  variant="primary"
                  loading={busyAction === "linked:stop"}
                  disabled={busy}
                  onClick={() =>
                    void handleLinkedMutation("stop", t("Linked device paused ($0/mo)."))
                  }
                >
                  {t("Pause now")}
                </Button>
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setLinkedConfirm(null)}
                >
                  {t("Cancel")}
                </Button>
              </div>
            </div>
          ) : isOwner && linkedConfirm === "relink" ? (
            <div
              className="wa-inline-confirm warn"
              role="region"
              aria-label={t("Start fresh QR pairing?")}
            >
              <strong>{t("Start fresh QR pairing?")}</strong>
              <p>
                {t(
                  "Clears the expired session and generates a new QR code to scan with your phone.",
                )}
              </p>
              <div className="wa-actions-row">
                <Button
                  variant="primary"
                  loading={busyAction === "linked:relink"}
                  disabled={busy}
                  onClick={() => void handleLinkedRelink()}
                >
                  {t("Generate new QR")}
                </Button>
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setLinkedConfirm(null)}
                >
                  {t("Cancel")}
                </Button>
              </div>
            </div>
          ) : !snapshot.linked.available ? (
            <>
              <div className="wa-notice warn" role="alert">
                <div className="wa-notice-body">
                  <IconWarning size={15} />
                  <div>
                    <strong>{t("Linked WhatsApp service is unavailable")}</strong>
                    <p>{t("Try checking status again in a moment.")}</p>
                  </div>
                </div>
              </div>
              <div className="wa-card-footer">
                <div className="wa-card-footer-left">
                  <Button
                    size="sm"
                    loading={busyAction === "recheck"}
                    disabled={busy}
                    onClick={() => void handleRecheck()}
                  >
                    {t("Retry")}
                  </Button>
                </div>
              </div>
            </>
          ) : !snapshot.linked.granted || snapshot.linked.state === "not_granted" ? (
            <>
              <div className="wa-notice">
                <div className="wa-notice-body">
                  <IconLock size={15} />
                  <div>
                    <strong>{t("Linked device not enabled")}</strong>
                    <p>
                      {t(
                        "Linked device pairing is not enabled for this workspace. Use the Official API or contact your administrator.",
                      )}
                    </p>
                  </div>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button disabled={busy} onClick={() => void handleSelectMode("official")}>
                      {t("Switch to Official API")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : effectiveState === "idle" ? (
            <>
              <div className="wa-status-box">
                <IconThreads size={16} />
                <div>
                  <strong>{t("No device linked yet")}</strong>
                  <p>
                    {t(
                      "Link directly on your phone with an 8-digit code or scan a QR code to handle Inbox messages in Cadence.",
                    )}
                  </p>
                </div>
              </div>
              {renderPairMethodSection()}
              {isOwner && pairMethod === "qr" ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      loading={busyAction === "linked:start"}
                      disabled={busy}
                      onClick={() => void handleLinkedMutation("start")}
                    >
                      {t("Link a device")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : effectiveState === "connecting" ? (
            <>
              <div className="wa-status-box" role="status">
                <span className="wa-spinner" aria-hidden="true" />
                <div>
                  <strong>
                    {justScanned
                      ? t("QR scanned — linking your device…")
                      : t("Starting WhatsApp session…")}
                  </strong>
                  <p>
                    {justScanned
                      ? t("Finishing encryption handshake with WhatsApp. This usually takes 5–15 seconds.")
                      : t("Usually takes 10–20 seconds.")}
                  </p>
                </div>
              </div>
              {pollErrorCount >= 2 ? (
                <div className="wa-notice warn" role="status">
                  <div className="wa-notice-body">
                    <IconWarning size={15} />
                    <div>
                      <p>{t("Status check delayed — retrying…")}</p>
                    </div>
                  </div>
                </div>
              ) : null}
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-right">
                    <Button
                      variant="ghost"
                      disabled={busy}
                      onClick={() => void handleLinkedMutation("stop")}
                    >
                      {t("Cancel")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : effectiveState === "pairing" ? (
            !isOwner ? (
              <div className="wa-status-box">
                <IconLock size={15} />
                <div>
                  <strong>{t("Waiting for owner to scan QR")}</strong>
                  <p>{t("Only workspace owners can pair devices or change connection settings.")}</p>
                </div>
              </div>
            ) : (
              <>
                {renderPairMethodSection()}
                {pairMethod === "code" ? (
                  <div className="wa-card-footer">
                    <div className="wa-card-footer-left">
                      <Button
                        size="sm"
                        variant="ghost"
                        icon={<IconRefresh size={12} />}
                        loading={busyAction === "recheck"}
                        disabled={busy}
                        onClick={() => void handleRecheck()}
                      >
                        {t("Refresh")}
                      </Button>
                    </div>
                    <div className="wa-card-footer-right">
                      <Button
                        variant="ghost"
                        disabled={busy}
                        onClick={() => void handleLinkedMutation("stop")}
                      >
                        {t("Cancel")}
                      </Button>
                    </div>
                  </div>
                ) : !qrMatrix ? (
                  <>
                    <div className="wa-notice warn">
                      <div className="wa-notice-body">
                        <IconWarning size={15} />
                        <div>
                          <strong>{t("QR code is preparing or expired")}</strong>
                          <p>{t("Refresh or generate a new QR code to continue linking your phone.")}</p>
                        </div>
                      </div>
                    </div>
                    <div className="wa-card-footer">
                      <div className="wa-card-footer-left">
                        <Button
                          variant="primary"
                          icon={<IconRefresh size={13} />}
                          loading={busyAction === "recheck"}
                          disabled={busy}
                          onClick={() => void handleRecheck()}
                        >
                          {t("Refresh")}
                        </Button>
                        <Button
                          loading={busyAction === "linked:relink"}
                          disabled={busy}
                          onClick={() => void handleLinkedRelink()}
                        >
                          {t("Generate new QR")}
                        </Button>
                      </div>
                      <div className="wa-card-footer-right">
                        <Button
                          variant="ghost"
                          disabled={busy}
                          onClick={() => void handleLinkedMutation("stop")}
                        >
                          {t("Cancel")}
                        </Button>
                      </div>
                    </div>
                  </>
                ) : (
                  <>
                    {failureHint ? (
                      <div className="wa-notice warn" role="status">
                        <div className="wa-notice-body">
                          <IconWarning size={15} />
                          <div>
                            <p>{failureHint}</p>
                          </div>
                        </div>
                      </div>
                    ) : null}
                    <div className="wa-qr-panel">
                      <div className="wa-qr-box">
                        <div className="wa-qr-wrap">
                          <svg
                            viewBox={`-4 -4 ${qrMatrix.size + 8} ${qrMatrix.size + 8}`}
                            width={256}
                            height={256}
                            role="img"
                            aria-label={t("WhatsApp pairing QR code")}
                          >
                            <rect
                              x={-4}
                              y={-4}
                              width={qrMatrix.size + 8}
                              height={qrMatrix.size + 8}
                              fill="#ffffff"
                            />
                            <path d={qrSvgPath(qrMatrix)} fill="#000000" />
                          </svg>
                        </div>
                        <div className="wa-qr-meta">
                          <span className="wa-qr-live">
                            <span className="wa-pulse" aria-hidden="true" />
                            <span>
                              {pollErrorCount >= 2
                                ? t("Status check delayed — retrying…")
                                : snapshot.linked.qr_seq
                                  ? t("Live · QR #{n}").replace("{n}", () =>
                                      String(snapshot.linked.available ? (snapshot.linked.qr_seq ?? 1) : 1),
                                    )
                                  : t("Live · waiting for scan")}
                            </span>
                          </span>
                          <Button
                            size="sm"
                            variant="ghost"
                            icon={<IconRefresh size={12} />}
                            disabled={busy}
                            onClick={() => void handleRecheck()}
                          >
                            {t("Refresh")}
                          </Button>
                        </div>
                      </div>
                      <div className="wa-qr-steps">
                        <strong>{t("Scan with WhatsApp")}</strong>
                        <ol>
                          <li>{t("Open WhatsApp on your phone.")}</li>
                          <li>{t("Go to Settings → Linked Devices → Link a Device.")}</li>
                          <li>{t("Point your camera at this QR code.")}</li>
                        </ol>
                      </div>
                    </div>
                    <div className="wa-card-footer">
                      <div className="wa-card-footer-left">
                        <Button
                          size="sm"
                          disabled={busy}
                          onClick={() => setLinkedConfirm("relink")}
                        >
                          {t("Generate new QR")}
                        </Button>
                      </div>
                      <div className="wa-card-footer-right">
                        <Button
                          variant="ghost"
                          disabled={busy}
                          onClick={() => void handleLinkedMutation("stop")}
                        >
                          {t("Cancel")}
                        </Button>
                      </div>
                    </div>
                  </>
                )}
              </>
            )
          ) : effectiveState === "stopped" ? (
            <>
              <div className="wa-notice warn">
                <div className="wa-notice-body">
                  <IconInfo size={15} />
                  <div>
                    <strong>{t("Linked device is paused")}</strong>
                    <p>
                      {t(
                        "Hosting is paused ($0/mo). Your WhatsApp phone is still linked—resume anytime without scanning a QR code.",
                      )}
                    </p>
                  </div>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      loading={busyAction === "linked:start"}
                      disabled={busy}
                      onClick={() =>
                        void handleLinkedMutation("start", t("Resuming Linked WhatsApp session…"))
                      }
                    >
                      {t("Resume")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : effectiveState === "disconnected" ? (
            <>
              <div className="wa-status-box" role="status">
                <span className="wa-spinner" aria-hidden="true" />
                <div>
                  <strong>{t("Reconnecting…")}</strong>
                  <p>{failureHint ?? t("Connection interrupted. Reconnecting automatically…")}</p>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button disabled={busy} onClick={() => setLinkedConfirm("pause")}>
                      {t("Pause")}
                    </Button>
                    <Button
                      size="sm"
                      disabled={busy}
                      onClick={() => void handleLinkedMutation("start")}
                    >
                      {t("Retry")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : effectiveState === "reauthorization_required" ? (
            <>
              <div className="wa-notice fail">
                <div className="wa-notice-body">
                  <IconWarning size={15} />
                  <div>
                    <strong>{t("Session expired")}</strong>
                    <p>
                      {t(
                        "This device was logged out from your phone. Scan a new QR code to reconnect.",
                      )}
                    </p>
                  </div>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      icon={<IconRefresh size={13} />}
                      disabled={busy}
                      onClick={() => setLinkedConfirm("relink")}
                    >
                      {t("Scan new QR")}
                    </Button>
                  </div>
                  <div className="wa-card-footer-right">
                    <Button
                      variant="ghost"
                      disabled={busy}
                      onClick={() => void handleLinkedMutation("stop")}
                    >
                      {t("Pause")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : (
            <>
              <div className="wa-rows">
                <div className="wa-row">
                  <span className="wa-row-label">{t("Status")}</span>
                  <span className="wa-row-val">{t("Active · Messages syncing")}</span>
                </div>
                <div className="wa-row">
                  <span className="wa-row-label">{t("Hosting")}</span>
                  <span className="wa-row-val">{t("Running · Pause anytime for $0/mo")}</span>
                </div>
                <div className="wa-row">
                  <span className="wa-row-label">{t("Features")}</span>
                  <span className="wa-row-val">{t("Inbox & direct replies")}</span>
                </div>
                <div className="wa-row">
                  <span className="wa-row-label">{t("AI automation")}</span>
                  <span className="wa-row-val">
                    <Button size="sm" variant="ghost" onClick={() => setActiveTab("ai")}>
                      {t("Configure in AI Agent →")}
                    </Button>
                  </span>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button disabled={busy} onClick={() => setLinkedConfirm("pause")}>
                      {t("Pause")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          )}
        </section>
        {showLinkedDangerZone ? (
          <div className="wa-accordion" data-open={effectiveDangerOpen ? "true" : "false"}>
            <button
              type="button"
              className="wa-accordion-trigger"
              aria-expanded={effectiveDangerOpen}
              onClick={() => setDangerOpen((open) => !open)}
            >
              <span className="wa-accordion-left">
                <span className="wa-accordion-chevron" aria-hidden="true">▸</span>
                <span id={dangerHeadingId}>{t("Danger zone")}</span>
              </span>
              <span className="wa-accordion-meta">{t("Reset conversations or disconnect device")}</span>
            </button>
            {effectiveDangerOpen && (
            <div className="wa-accordion-body">
            <div className="wa-danger-rows">
              <div className="wa-danger-row">
                <div className="wa-danger-row-head">
                  <div className="wa-danger-row-copy">
                    <strong>{t("Reset all conversations")}</strong>
                    <p>
                      {t(
                        "Deletes synced Linked WhatsApp chats, messages, media previews, and AI pauses in Cadence. Keeps your phone linked and never deletes messages on your phone.",
                      )}
                    </p>
                  </div>
                  {linkedConfirm !== "reset_conversations" ? (
                    <div className="wa-danger-row-action">
                      <Button
                        size="sm"
                        variant="danger"
                        disabled={busy}
                        onClick={() => setLinkedConfirm("reset_conversations")}
                      >
                        {t("Reset all conversations")}
                      </Button>
                    </div>
                  ) : null}
                </div>
                {linkedConfirm === "reset_conversations" ? (
                  <div
                    className="wa-inline-confirm danger"
                    role="region"
                    aria-label={t("Reset all conversations?")}
                  >
                    <strong>{t("Reset all conversations?")}</strong>
                    <p>
                      {t(
                        "Requires a 6-digit verification code emailed to your workspace owner account.",
                      )}
                    </p>
                    {!resetChallenge ? (
                      <div className="wa-actions-row">
                        <Button
                          variant="danger"
                          loading={busyAction === "linked:reset_otp"}
                          disabled={busy}
                          onClick={() => void handleSendResetCode()}
                        >
                          {t("Send 6-digit code")}
                        </Button>
                        <Button
                          variant="ghost"
                          disabled={busy}
                          onClick={closeResetConversationsConfirm}
                        >
                          {t("Cancel")}
                        </Button>
                      </div>
                    ) : (
                      <>
                        <p className="wa-otp-meta">
                          <span>
                            {resetChallenge.email_hint
                              ? `${t("Verification code sent to")} ${resetChallenge.email_hint}`
                              : t("Verification code sent to your owner email.")}
                          </span>
                          <span aria-hidden="true"> · </span>
                          <span>
                            {otpExpired
                              ? t("Code expired — send a new code.")
                              : t("Expires in {time}").replace("{time}", () =>
                                  formatCountdown(otpRemainingSec),
                                )}
                          </span>
                        </p>
                        <div className="wa-otp-row">
                          <input
                            ref={resetOtpInputRef}
                            type="text"
                            inputMode="numeric"
                            autoComplete="one-time-code"
                            maxLength={6}
                            pattern="[0-9]{6}"
                            className="field wa-otp-input"
                            aria-label={t("6-digit verification code")}
                            placeholder="000000"
                            disabled={busy}
                            value={resetOtpCode}
                            onChange={(e) =>
                              setResetOtpCode(e.target.value.replace(/\D/g, "").slice(0, 6))
                            }
                            onPaste={(e) => {
                              const pasted = e.clipboardData?.getData("text") ?? "";
                              const digits = pasted.replace(/\D/g, "").slice(0, 6);
                              if (!digits) return;
                              e.preventDefault();
                              setResetOtpCode(digits);
                            }}
                            onKeyDown={(e) => {
                              if (
                                e.key === "Enter" &&
                                !otpExpired &&
                                /^\d{6}$/.test(resetOtpCode.trim()) &&
                                !busy
                              ) {
                                e.preventDefault();
                                void handleConfirmResetConversations();
                              }
                            }}
                          />
                          <Button
                            variant="danger"
                            loading={busyAction === "linked:reset_conversations"}
                            disabled={
                              busy || otpExpired || !/^\d{6}$/.test(resetOtpCode.trim())
                            }
                            onClick={() => void handleConfirmResetConversations()}
                          >
                            {t("Confirm reset")}
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            loading={busyAction === "linked:reset_otp"}
                            disabled={busy || resendCooldownSec > 0}
                            onClick={() => void handleSendResetCode()}
                          >
                            {resendCooldownSec > 0
                              ? t("Resend in {s}s").replace("{s}", () =>
                                  String(resendCooldownSec),
                                )
                              : t("Resend code")}
                          </Button>
                          <Button
                            variant="ghost"
                            disabled={busy}
                            onClick={closeResetConversationsConfirm}
                          >
                            {t("Cancel")}
                          </Button>
                        </div>
                      </>
                    )}
                    {resetOtpError ? (
                      <p className="wa-inline-error" role="alert">
                        {resetOtpError}
                      </p>
                    ) : null}
                  </div>
                ) : null}
              </div>

              {effectiveState !== "reauthorization_required" ? (
                <div className="wa-danger-row">
                  <div className="wa-danger-row-head">
                    <div className="wa-danger-row-copy">
                      <strong>{t("Disconnect device")}</strong>
                      <p>
                        {t(
                          "Signs out this Linked WhatsApp session and clears saved device credentials. Reconnecting later requires scanning a new QR code.",
                        )}
                      </p>
                    </div>
                    {linkedConfirm !== "disconnect" ? (
                      <div className="wa-danger-row-action">
                        <Button
                          size="sm"
                          variant="danger"
                          disabled={busy}
                          onClick={() => setLinkedConfirm("disconnect")}
                        >
                          {t("Disconnect device")}
                        </Button>
                      </div>
                    ) : null}
                  </div>
                  {linkedConfirm === "disconnect" ? (
                    <div
                      className="wa-inline-confirm danger"
                      role="region"
                      aria-label={t("Disconnect and unlink this device?")}
                    >
                      <strong>{t("Disconnect and unlink this device?")}</strong>
                      <div className="wa-actions-row">
                        <Button
                          variant="danger"
                          loading={busyAction === "linked:reset"}
                          disabled={busy}
                          onClick={() =>
                            void handleLinkedMutation(
                              "reset",
                              t("Session cleared. Scan a new QR code to re-link."),
                            )
                          }
                        >
                          {t("Disconnect & unlink")}
                        </Button>
                        <Button
                          variant="ghost"
                          disabled={busy}
                          onClick={() => setLinkedConfirm(null)}
                        >
                          {t("Cancel")}
                        </Button>
                      </div>
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
            </div>
            )}
          </div>
        ) : null}
        </>
      ) : (
        <section className="wa-conn-card" aria-labelledby={cardHeadingId}>
          <div className="wa-conn-head">
            <div className="wa-conn-identity">
              <span className="wa-section-icon" aria-hidden="true">
                <IconConnection size={18} />
              </span>
              <div className="wa-conn-identity-text">
                <h2 id={cardHeadingId}>
                  {snapshot.official.available && snapshot.official.display_phone_number
                    ? snapshot.official.display_phone_number
                    : t("Official API")}
                </h2>
                <p>
                  {snapshot.official.available && snapshot.official.verified_name
                    ? snapshot.official.verified_name
                    : t("Meta Business Cloud API via FavCRM")}
                </p>
              </div>
            </div>
            <div className="wa-conn-head-right">
              <span className={`wa-badge ${officialMeta.tone}`}>
                <span className={`wa-dot ${officialMeta.dot}`} aria-hidden="true" />
                {t(officialMeta.cardLabel)}
              </span>
              {isOwner && !officialUncertain && !officialConfirm ? (
                <Button
                  size="sm"
                  variant="ghost"
                  icon={<IconRefresh size={13} />}
                  aria-label={t("Refresh")}
                  disabled={busy}
                  onClick={() => void handleRecheck()}
                />
              ) : null}
            </div>
          </div>

          {officialUncertain ? (
            <>
              <div className="wa-notice warn" role="alert">
                <div className="wa-notice-body">
                  <IconWarning size={15} />
                  <div>
                    <strong>{t("Couldn’t confirm the latest status")}</strong>
                    <p>
                      {t(
                        "The request timed out before confirming whether anything changed. Check status before trying again.",
                      )}
                    </p>
                  </div>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      icon={<IconRefresh size={13} />}
                      loading={busyAction === "recheck"}
                      disabled={busy}
                      onClick={() => void handleRecheck()}
                    >
                      {t("Check status")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : isOwner && officialConfirm === "pause" ? (
            <div
              className="wa-inline-confirm warn"
              role="region"
              aria-label={t("Pause Official API?")}
            >
              <strong>{t("Pause Official API?")}</strong>
              <p>
                {t(
                  "Pauses Official API messaging for this workspace without disconnecting Meta or FavCRM.",
                )}
              </p>
              <div className="wa-actions-row">
                <Button
                  variant="primary"
                  loading={busyAction === "official:stop"}
                  disabled={busy}
                  onClick={() => void handleOfficialMutation("stop", t("Official API paused."))}
                >
                  {t("Pause now")}
                </Button>
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setOfficialConfirm(null)}
                >
                  {t("Cancel")}
                </Button>
              </div>
            </div>
          ) : isOwner && officialConfirm === "disconnect" ? (
            <div
              className="wa-inline-confirm danger"
              role="region"
              aria-label={t("Disconnect FavCRM workspace?")}
            >
              <strong>{t("Disconnect FavCRM workspace?")}</strong>
              <p>
                {t(
                  "Revokes the FavCRM grant for this workspace and stops Official API access until re-linked.",
                )}
              </p>
              <div className="wa-actions-row">
                <Button
                  variant="danger"
                  loading={busyAction === "official:disconnect"}
                  disabled={busy}
                  onClick={() =>
                    void handleOfficialMutation("disconnect", t("FavCRM workspace disconnected."))
                  }
                >
                  {t("Disconnect FavCRM")}
                </Button>
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setOfficialConfirm(null)}
                >
                  {t("Cancel")}
                </Button>
              </div>
            </div>
          ) : !snapshot.official.available ? (
            <>
              <div className="wa-notice warn">
                <div className="wa-notice-body">
                  <IconWarning size={15} />
                  <div>
                    <strong>{t("Official WhatsApp status unavailable")}</strong>
                    <p>{t("Try checking status again in a moment.")}</p>
                  </div>
                </div>
              </div>
              <div className="wa-card-footer">
                <div className="wa-card-footer-left">
                  <Button
                    size="sm"
                    loading={busyAction === "recheck"}
                    disabled={busy}
                    onClick={() => void handleRecheck()}
                  >
                    {t("Retry")}
                  </Button>
                </div>
              </div>
            </>
          ) : snapshot.official.paused ? (
            <>
              <div className="wa-notice warn">
                <div className="wa-notice-body">
                  <IconInfo size={15} />
                  <div>
                    <strong>{t("Official API is paused")}</strong>
                    <p>
                      {t(
                        "Workspace pause overlay is active. Your FavCRM and Meta setup remains untouched—resume anytime.",
                      )}
                    </p>
                  </div>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      loading={busyAction === "official:start"}
                      disabled={busy}
                      onClick={() =>
                        void handleOfficialMutation("start", t("Official API resumed."))
                      }
                    >
                      {t("Resume")}
                    </Button>
                  </div>
                  <div className="wa-card-footer-right">
                    <Button
                      loading={busyAction === "official:connect"}
                      disabled={busy}
                      onClick={() => void handleOfficialMutation("connect")}
                    >
                      {t("Manage in FavCRM")} ↗
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : snapshot.official.connected ? (
            <>
              <div className="wa-rows">
                <div className="wa-row">
                  <span className="wa-row-label">{t("Status")}</span>
                  <span className="wa-row-val">{t("Active · Messages & webhooks live")}</span>
                </div>
                {snapshot.official.company_name ? (
                  <div className="wa-row">
                    <span className="wa-row-label">{t("Business")}</span>
                    <span className="wa-row-val">{snapshot.official.company_name}</span>
                  </div>
                ) : null}
                {snapshot.official.display_phone_number ? (
                  <div className="wa-row">
                    <span className="wa-row-label">{t("Phone number")}</span>
                    <span className="wa-row-val wa-mono">
                      {snapshot.official.display_phone_number}
                    </span>
                  </div>
                ) : null}
                {snapshot.official.webhook ? (
                  <div className="wa-row">
                    <span className="wa-row-label">{t("Webhook")}</span>
                    <span className="wa-row-val">
                      {snapshot.official.webhook.subscribed
                        ? t("Subscribed")
                        : t("Pending verification")}
                    </span>
                  </div>
                ) : null}
                <div className="wa-row">
                  <span className="wa-row-label">{t("Features")}</span>
                  <span className="wa-row-val">
                    {t("Inbox, Templates, Broadcasts & AI Agent")}
                  </span>
                </div>
                <div className="wa-row">
                  <span className="wa-row-label">{t("AI automation")}</span>
                  <span className="wa-row-val">
                    <Button size="sm" variant="ghost" onClick={() => setActiveTab("ai")}>
                      {t("Configure in AI Agent →")}
                    </Button>
                  </span>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button disabled={busy} onClick={() => setOfficialConfirm("pause")}>
                      {t("Pause")}
                    </Button>
                    <Button
                      loading={busyAction === "official:rescope"}
                      disabled={busy}
                      onClick={() =>
                        void handleOfficialMutation("rescope", t("FavCRM permissions updated."))
                      }
                    >
                      {t("Rescope")}
                    </Button>
                    <Button
                      variant="danger"
                      disabled={busy}
                      onClick={() => setOfficialConfirm("disconnect")}
                    >
                      {t("Disconnect")}
                    </Button>
                  </div>
                  <div className="wa-card-footer-right">
                    <Button
                      loading={busyAction === "official:connect"}
                      disabled={busy}
                      onClick={() => void handleOfficialMutation("connect")}
                    >
                      {t("Manage in FavCRM")} ↗
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : snapshot.official.binding_status !== "active" ? (
            <>
              <div className="wa-status-box">
                <IconConnection size={16} />
                <div>
                  <strong>
                    {snapshot.official.binding_status === "revoked"
                      ? t("FavCRM connection disconnected")
                      : t("Connect your FavCRM account")}
                  </strong>
                  <p>
                    {snapshot.official.binding_status === "revoked"
                      ? t("Reconnect with FavCRM to restore Official WhatsApp Business API access.")
                      : t(
                          "Sign in or choose your FavCRM company to enable Official WhatsApp Business API.",
                        )}
                  </p>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      loading={busyAction === "official:connect"}
                      disabled={busy}
                      onClick={() => void handleOfficialMutation("connect")}
                    >
                      {t("Connect with FavCRM")} ↗
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          ) : (
            <>
              <div className="wa-status-box">
                <IconConnection size={16} />
                <div>
                  <strong>{t("Set up your WhatsApp number")}</strong>
                  <p>
                    {snapshot.official.company_name
                      ? t(
                          "Linked to {name}. Connect a Meta Business Cloud number through FavCRM to start messaging.",
                        ).replace("{name}", () => snapshot.official.available && snapshot.official.company_name ? snapshot.official.company_name : "")
                      : t(
                          "Connect a Meta Business Cloud number through FavCRM to unlock Templates, Broadcasts, and AI Agent.",
                        )}
                  </p>
                </div>
              </div>
              {isOwner ? (
                <div className="wa-card-footer">
                  <div className="wa-card-footer-left">
                    <Button
                      variant="primary"
                      loading={busyAction === "official:connect"}
                      disabled={busy}
                      onClick={() => void handleOfficialMutation("connect")}
                    >
                      {t("Set up WhatsApp number in FavCRM")} ↗
                    </Button>
                    <Button
                      loading={busyAction === "official:rescope"}
                      disabled={busy}
                      onClick={() =>
                        void handleOfficialMutation("rescope", t("FavCRM permissions updated."))
                      }
                    >
                      {t("Rescope")}
                    </Button>
                    <Button
                      variant="danger"
                      disabled={busy}
                      onClick={() => setOfficialConfirm("disconnect")}
                    >
                      {t("Disconnect")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </>
          )}

          {officialAuthUrl ? (
            <div className="wa-notice" role="status">
              <div className="wa-notice-body">
                <IconInfo size={15} />
                <div>
                  <strong>{t("FavCRM authorization link ready")}</strong>
                  <p>
                    <a href={officialAuthUrl} target="_blank" rel="noopener noreferrer">
                      {t("Continue setup in FavCRM")} ↗
                    </a>
                  </p>
                </div>
              </div>
            </div>
          ) : null}
        </section>
      )}
        </>
      ) : (
        <WhatsAppAiControlSection
          installId={installId}
          isOwner={isOwner}
          activeProvider={snapshot.active_provider}
          view={visibleTab === "debug" ? "debug" : "ai"}
          onSwitchTab={setActiveTab}
          onChanged={() => changedRef.current?.()}
          onOpenSetupChat={onOpenSetupChat}
        />
      )}

      <footer className="wa-privacy-foot">
        <IconLock size={13} />
        <span>
          {isOwner
            ? t("Pairing codes and connection controls are private to workspace owners.")
            : t("Only workspace owners can pair devices or change connection settings.")}
        </span>
      </footer>
    </main>
  );
}
