import { useId, type RefObject } from "react";
import Button from "../../ui/Button";
import { useTranslate } from "../../lib/locale";
import type { LinkedResetOtpChallenge, LinkedWhatsAppState } from "./whatsappSettings";
import { formatCountdown, type LinkedConfirmKind } from "./whatsAppSettingsModel";

export type WhatsAppLinkedDangerZoneProps = {
  effectiveDangerOpen: boolean;
  onToggleOpen: () => void;
  effectiveState: LinkedWhatsAppState;
  linkedConfirm: LinkedConfirmKind;
  onSetLinkedConfirm: (kind: LinkedConfirmKind) => void;
  busy: boolean;
  busyAction: string | null;
  resetChallenge: LinkedResetOtpChallenge | null;
  resetOtpCode: string;
  onResetOtpCodeChange: (value: string) => void;
  resetOtpError: string | null;
  resetOtpInputRef: RefObject<HTMLInputElement | null>;
  otpRemainingSec: number;
  otpExpired: boolean;
  resendCooldownSec: number;
  onSendResetCode: () => void;
  onConfirmResetConversations: () => void;
  onCloseResetConversationsConfirm: () => void;
  onDisconnectDevice: () => void;
};

export default function WhatsAppLinkedDangerZone({
  effectiveDangerOpen,
  onToggleOpen,
  effectiveState,
  linkedConfirm,
  onSetLinkedConfirm,
  busy,
  busyAction,
  resetChallenge,
  resetOtpCode,
  onResetOtpCodeChange,
  resetOtpError,
  resetOtpInputRef,
  otpRemainingSec,
  otpExpired,
  resendCooldownSec,
  onSendResetCode,
  onConfirmResetConversations,
  onCloseResetConversationsConfirm,
  onDisconnectDevice,
}: WhatsAppLinkedDangerZoneProps) {
  const t = useTranslate();
  const dangerHeadingId = useId();

  return (
    <div className="wa-accordion" data-open={effectiveDangerOpen ? "true" : "false"}>
      <button
        type="button"
        className="wa-accordion-trigger"
        aria-expanded={effectiveDangerOpen}
        onClick={onToggleOpen}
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
                      onClick={() => onSetLinkedConfirm("reset_conversations")}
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
                        onClick={onSendResetCode}
                      >
                        {t("Send 6-digit code")}
                      </Button>
                      <Button
                        variant="ghost"
                        disabled={busy}
                        onClick={onCloseResetConversationsConfirm}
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
                            onResetOtpCodeChange(e.target.value.replace(/\D/g, "").slice(0, 6))
                          }
                          onPaste={(e) => {
                            const pasted = e.clipboardData?.getData("text") ?? "";
                            const digits = pasted.replace(/\D/g, "").slice(0, 6);
                            if (!digits) return;
                            e.preventDefault();
                            onResetOtpCodeChange(digits);
                          }}
                          onKeyDown={(e) => {
                            if (
                              e.key === "Enter" &&
                              !otpExpired &&
                              /^\d{6}$/.test(resetOtpCode.trim()) &&
                              !busy
                            ) {
                              e.preventDefault();
                              onConfirmResetConversations();
                            }
                          }}
                        />
                        <Button
                          variant="danger"
                          loading={busyAction === "linked:reset_conversations"}
                          disabled={
                            busy || otpExpired || !/^\d{6}$/.test(resetOtpCode.trim())
                          }
                          onClick={onConfirmResetConversations}
                        >
                          {t("Confirm reset")}
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          loading={busyAction === "linked:reset_otp"}
                          disabled={busy || resendCooldownSec > 0}
                          onClick={onSendResetCode}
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
                          onClick={onCloseResetConversationsConfirm}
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
                        onClick={() => onSetLinkedConfirm("disconnect")}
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
                        onClick={onDisconnectDevice}
                      >
                        {t("Disconnect & unlink")}
                      </Button>
                      <Button
                        variant="ghost"
                        disabled={busy}
                        onClick={() => onSetLinkedConfirm(null)}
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
  );
}
