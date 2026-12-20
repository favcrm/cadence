import { ApiError } from "../../lib/apiError";
import type { WhatsAppSettingsTab } from "./WhatsAppAiControlSection";
import type {
  LinkedWhatsAppFailureReason,
  LinkedWhatsAppSnapshot,
  LinkedWhatsAppState,
  OfficialWhatsAppSnapshot,
  WhatsAppProvider,
  WhatsAppSettingsSnapshot,
} from "./whatsappSettings";

export type LinkedConfirmKind = "pause" | "disconnect" | "relink" | "reset_conversations" | null;
export type OfficialConfirmKind = "pause" | "disconnect" | null;
export type BadgeTone = "ok" | "warn" | "bad" | "accent" | "muted";
export type StatusNoticeState = { text: string; actionHref?: string; actionLabel?: string } | null;

export function isDebugParamEnabled(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return new URLSearchParams(window.location.search).get("debug") === "1";
  } catch {
    return false;
  }
}

export function effectiveLinkedState(linked: LinkedWhatsAppSnapshot): LinkedWhatsAppState {
  if (!linked.available) return "idle";
  if (linked.state === "stopped" && linked.has_credentials === false) return "idle";
  return linked.state;
}

export function chooseInitialTab(snapshot: WhatsAppSettingsSnapshot): WhatsAppSettingsTab {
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

export function normalizeEpochMs(ts: number): number {
  return ts < 1e12 ? ts * 1000 : ts;
}

export function formatCountdown(seconds: number): string {
  const safe = Math.max(0, Math.floor(seconds));
  const m = Math.floor(safe / 60);
  const s = safe % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function resetSuccessNotice(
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

export function chooseInitialMode(
  snapshot: WhatsAppSettingsSnapshot,
  initialMode: WhatsAppProvider | null | undefined,
): WhatsAppProvider {
  if (initialMode === "linked" || initialMode === "official") return initialMode;
  if (snapshot.active_provider === "linked" || snapshot.active_provider === "official") {
    return snapshot.active_provider;
  }
  if (
    snapshot.official.available &&
    snapshot.official.connected &&
    (!snapshot.linked.available || !snapshot.linked.connected)
  ) {
    return "official";
  }
  return "linked";
}

export function linkedBadgeMeta(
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

export function officialBadgeMeta(official: OfficialWhatsAppSnapshot): {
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

export function formatError(err: unknown, t: (english: string) => string, fallback: string): string {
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

export function linkedFailureHint(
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
