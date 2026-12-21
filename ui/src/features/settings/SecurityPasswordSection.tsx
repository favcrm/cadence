import { useEffect, useState, type FormEvent } from "react";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Switch from "../../ui/Switch";
import type { ToastMsg } from "../../ui/Toast";
import {
  isRecord,
  postSecurity,
  translateSecurityError,
  type AccountSecurityState,
} from "./securityApi";
import { formatTemplate } from "./WorkspaceTwoFactorPolicy";

/** Password change, set-password, and reset-email section in Settings → Security. */
export default function SecurityPasswordSection({
  sectionId,
  state,
  resetSeq,
  onReload,
  onStateChange,
  onReauthNotice,
  showToast,
}: {
  sectionId: string;
  state: AccountSecurityState;
  resetSeq: number;
  onReload: () => Promise<void>;
  onStateChange?: (updater: (prev: AccountSecurityState) => AccountSecurityState) => void;
  onReauthNotice: () => void;
  showToast: (kind: ToastMsg["kind"], text: string) => void;
}) {
  const t = useTranslate();
  const [pwOpen, setPwOpen] = useState(false);
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [showPw, setShowPw] = useState(false);
  const [revokeOtherSessions, setRevokeOtherSessions] = useState(true);
  const [pwBusy, setPwBusy] = useState(false);
  const [pwError, setPwError] = useState<string | null>(null);
  const [resetBusy, setResetBusy] = useState(false);
  const [resetNotice, setResetNotice] = useState<string | null>(null);
  const [resetError, setResetError] = useState<string | null>(null);

  useEffect(() => {
    if (resetSeq === 0) return;
    setCurrentPassword("");
    setNewPassword("");
    setConfirmPassword("");
    setShowPw(false);
    setPwOpen(false);
    setPwError(null);
    setResetNotice(null);
    setResetError(null);
  }, [resetSeq]);

  const resetPasswordForm = () => {
    setPwOpen(false);
    setCurrentPassword("");
    setNewPassword("");
    setConfirmPassword("");
    setShowPw(false);
    setPwError(null);
    setResetNotice(null);
    setResetError(null);
  };

  const submitPassword = async (event: FormEvent) => {
    event.preventDefault();
    if (pwBusy) return;
    setPwError(null);
    setResetNotice(null);
    setResetError(null);

    if (state.hasPassword && !currentPassword) {
      setPwError(t("Current password is required."));
      return;
    }
    if (newPassword.length < 8 || newPassword.length > 128) {
      setPwError(t("Password must be between 8 and 128 characters."));
      return;
    }
    if (newPassword !== confirmPassword) {
      setPwError(t("Passwords do not match."));
      return;
    }

    setPwBusy(true);
    try {
      if (state.hasPassword) {
        const result = await postSecurity("/api/account/security/password/change", {
          currentPassword,
          newPassword,
          revokeOtherSessions,
        });
        const revoked =
          isRecord(result) && typeof result.revokedOtherBoardSessions === "number"
            ? result.revokedOtherBoardSessions
            : 0;
        const reauthRequired = isRecord(result) && result.reauthRequired === true;
        if (onStateChange) {
          onStateChange((prev) => ({ ...prev, hasPassword: true }));
        } else if (!reauthRequired) {
          await onReload();
        }
        resetPasswordForm();
        if (reauthRequired) {
          onReauthNotice();
        } else if (revoked === 1) {
          showToast("ok", t("Password changed. Signed out 1 other session."));
        } else if (revoked > 1) {
          showToast(
            "ok",
            formatTemplate(t("Password changed. Signed out {count} other sessions."), {
              "{count}": String(revoked),
            }),
          );
        } else {
          showToast("ok", t("Password changed."));
        }
      } else {
        await postSecurity("/api/account/security/password/set", { newPassword });
        if (onStateChange) {
          onStateChange((prev) => ({ ...prev, hasPassword: true }));
        } else {
          await onReload();
        }
        resetPasswordForm();
        showToast("ok", t("Password set."));
      }
    } catch (failure) {
      setPwError(translateSecurityError(failure, t, "Could not update password. Try again."));
    } finally {
      setPwBusy(false);
    }
  };

  const triggerResetEmail = async () => {
    if (resetBusy || pwBusy) return;
    setResetBusy(true);
    setResetNotice(null);
    setResetError(null);
    try {
      const res = await postSecurity("/api/account/security/password/reset-email", {});
      const targetEmail = isRecord(res) && typeof res.email === "string" ? res.email : state.email;
      setResetNotice(formatTemplate(t("Reset link sent to {email}."), { "{email}": targetEmail }));
    } catch (failure) {
      setResetError(translateSecurityError(failure, t, "Could not send password reset email."));
    } finally {
      setResetBusy(false);
    }
  };

  return (
    <section className="security-section" aria-labelledby={sectionId}>
      <div className="security-row-head">
        <div className="security-row-meta">
          <h2 id={sectionId} className="text-cardtitle font-medium text-ink-100">
            {t("Password")}
          </h2>
          <div className="security-status-line">
            <span className="text-label text-ink-400">{state.email}</span>
            <span className={`security-chip ${state.hasPassword ? "security-chip-ok" : ""}`}>
              {t(state.hasPassword ? "Password set" : "No password set")}
            </span>
          </div>
          <p className="mt-1.5 text-label leading-relaxed text-ink-400">
            {t(
              state.hasPassword
                ? "Sign in with your password or an email verification code."
                : "You currently sign in with email codes. Set a password if you prefer password sign-in.",
            )}
          </p>
        </div>
        {!pwOpen && (
          <Button
            onClick={() => {
              setPwError(null);
              setResetNotice(null);
              setResetError(null);
              setPwOpen(true);
            }}
          >
            {t(state.hasPassword ? "Change password" : "Set password")}
          </Button>
        )}
      </div>

      {pwOpen && (
        <form noValidate className="security-panel" onSubmit={submitPassword}>
          {state.hasPassword && (
            <div className="security-field">
              <div className="security-label-row">
                <label htmlFor={`${sectionId}-cur-pw`} className="text-label text-ink-300">
                  {t("Current password")}
                </label>
                <button
                  type="button"
                  className="security-link-btn"
                  disabled={resetBusy || pwBusy}
                  onClick={() => void triggerResetEmail()}
                >
                  {t(resetBusy ? "Sending reset email…" : "Forgot password?")}
                </button>
              </div>
              <div className="security-input-wrap">
                <input
                  id={`${sectionId}-cur-pw`}
                  type={showPw ? "text" : "password"}
                  autoComplete="current-password"
                  value={currentPassword}
                  onChange={(e) => setCurrentPassword(e.target.value)}
                  className="field w-full"
                  disabled={pwBusy}
                />
                <button
                  type="button"
                  className="security-toggle-pw"
                  onClick={() => setShowPw((v) => !v)}
                  aria-pressed={showPw}
                  aria-label={t(showPw ? "Hide password" : "Show password")}
                >
                  {t(showPw ? "Hide" : "Show")}
                </button>
              </div>
              {resetNotice && (
                <p role="status" className="security-status-msg">
                  {resetNotice}
                </p>
              )}
              {resetError && (
                <p role="alert" className="security-error">
                  {resetError}
                </p>
              )}
            </div>
          )}

          <div className="security-field">
            <div className="security-label-row">
              <label htmlFor={`${sectionId}-new-pw`} className="text-label text-ink-300">
                {t("New password")}
              </label>
              {!state.hasPassword && (
                <button
                  type="button"
                  className="security-link-btn"
                  aria-pressed={showPw}
                  onClick={() => setShowPw((v) => !v)}
                >
                  {t(showPw ? "Hide password" : "Show password")}
                </button>
              )}
            </div>
            <input
              id={`${sectionId}-new-pw`}
              type={showPw ? "text" : "password"}
              autoComplete="new-password"
              value={newPassword}
              onChange={(e) => setNewPassword(e.target.value)}
              placeholder={t("At least 8 characters")}
              className="field w-full"
              disabled={pwBusy}
            />
          </div>

          <div className="security-field">
            <label htmlFor={`${sectionId}-confirm-pw`} className="text-label text-ink-300">
              {t("Confirm password")}
            </label>
            <input
              id={`${sectionId}-confirm-pw`}
              type={showPw ? "text" : "password"}
              autoComplete="new-password"
              value={confirmPassword}
              onChange={(e) => setConfirmPassword(e.target.value)}
              className="field w-full"
              disabled={pwBusy}
            />
          </div>

          {state.hasPassword && (
            <div className="security-switch-row">
              <div>
                <p className="text-secondary font-medium text-ink-200">
                  {t("Sign out other sessions")}
                </p>
                <p className="text-label text-ink-400">
                  {t("Sign out other browsers and CLI devices while keeping this session.")}
                </p>
              </div>
              <Switch
                id={`${sectionId}-revoke-others`}
                checked={revokeOtherSessions}
                onToggle={() => setRevokeOtherSessions((v) => !v)}
                label={t("Sign out other sessions")}
                disabled={pwBusy}
              />
            </div>
          )}

          {pwError && (
            <p role="alert" className="security-error">
              {pwError}
            </p>
          )}

          <div className="security-actions">
            <Button type="submit" variant="primary" loading={pwBusy}>
              {t(state.hasPassword ? "Change password" : "Set password")}
            </Button>
            <Button variant="ghost" disabled={pwBusy} onClick={resetPasswordForm}>
              {t("Cancel")}
            </Button>
          </div>
        </form>
      )}
    </section>
  );
}
