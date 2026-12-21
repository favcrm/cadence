import { useCallback, useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useTranslate } from "../../lib/locale";
import { onPrivateSessionReset } from "../../lib/privateSession";
import Button from "../../ui/Button";
import Toast, { type ToastMsg } from "../../ui/Toast";
import { encodeQrMatrix, qrSvgPath } from "./qrCode";
import SecurityPasskeysSection from "./SecurityPasskeysSection";
import SecurityPasswordSection from "./SecurityPasswordSection";
import {
  downloadBackupCodes,
  extractSecret,
  isRecord,
  postSecurity,
  putWorkspacePolicy,
  readSecurity,
  readWorkspacePolicy,
  translateSecurityError,
  type AccountSecurityState,
  type TwoFactorPanel,
  type TwoFactorSetup,
} from "./securityApi";
import WorkspaceTwoFactorPolicy, {
  formatTemplate,
  parseFutureMs,
  type OrgAuthPolicyDetail,
  type OrgTwoFactorMemberStatus,
} from "./WorkspaceTwoFactorPolicy";
import "./security.css";

export type { OrgAuthPolicyDetail, OrgTwoFactorMemberStatus };
export type { UserPasskey, AccountSecurityState } from "./securityApi";

export default function Security({
  onSessionInvalidated,
  isOwner = false,
}: {
  onSessionInvalidated?: () => void;
  isOwner?: boolean;
}) {
  const id = useId();
  const t = useTranslate();
  const tRef = useRef(t);
  tRef.current = t;
  const [state, setState] = useState<AccountSecurityState | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const loadGen = useRef(0);

  const [reauthNotice, setReauthNotice] = useState(false);
  const [resetSeq, setResetSeq] = useState(0);

  // Two-factor state
  const [tfaPanel, setTfaPanel] = useState<TwoFactorPanel>("none");
  const [tfaPassword, setTfaPassword] = useState("");
  const [tfaBusy, setTfaBusy] = useState(false);
  const [tfaError, setTfaError] = useState<string | null>(null);
  const [setup, setSetup] = useState<TwoFactorSetup | null>(null);
  const [verifyCode, setVerifyCode] = useState("");
  const [revealedCodes, setRevealedCodes] = useState<string[] | null>(null);
  const [copiedTarget, setCopiedTarget] = useState<"secret" | "codes" | null>(null);

  // Workspace 2FA policy state (owners only)
  const [orgPolicy, setOrgPolicy] = useState<OrgAuthPolicyDetail | null>(null);

  const [toast, setToast] = useState<ToastMsg | null>(null);
  const toastTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const showToast = useCallback((kind: ToastMsg["kind"], text: string) => {
    if (toastTimer.current) clearTimeout(toastTimer.current);
    setToast({ kind, text });
    toastTimer.current = setTimeout(() => setToast(null), 3500);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimer.current) clearTimeout(toastTimer.current);
      if (copyTimer.current) clearTimeout(copyTimer.current);
    };
  }, []);

  const clearSecrets = useCallback(() => {
    setResetSeq((n) => n + 1);
    setTfaPanel("none");
    setTfaPassword("");
    setTfaError(null);
    setSetup(null);
    setVerifyCode("");
    setRevealedCodes(null);
    setCopiedTarget(null);
  }, []);

  const load = useCallback(async (signal?: AbortSignal) => {
    const gen = ++loadGen.current;
    setLoading(true);
    setLoadError(null);
    try {
      const next = await readSecurity(signal);
      if (gen !== loadGen.current || signal?.aborted) return;
      setState(next);
      if (isOwner) {
        try {
          const policyDetail = await readWorkspacePolicy(signal);
          if (gen !== loadGen.current || signal?.aborted) return;
          setOrgPolicy(policyDetail);
        } catch {
          if (gen !== loadGen.current || signal?.aborted) return;
          setOrgPolicy(null);
        }
      } else {
        setOrgPolicy(null);
      }
    } catch (failure) {
      if (gen !== loadGen.current || signal?.aborted) return;
      setLoadError(translateSecurityError(failure, tRef.current, "Could not load account security settings."));
    } finally {
      if (gen === loadGen.current && !signal?.aborted) {
        setLoading(false);
      }
    }
  }, [isOwner]);

  useEffect(() => {
    const controller = new AbortController();
    void load(controller.signal);
    return () => controller.abort();
  }, [load]);

  useEffect(() => {
    return onPrivateSessionReset(() => {
      clearSecrets();
      setState(null);
      setOrgPolicy(null);
      setLoadError(null);
      setToast(null);
      setReauthNotice(false);
    });
  }, [clearSecrets]);

  const copyText = async (value: string, target: "secret" | "codes") => {
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
      showToast("warn", t("Copy unavailable. Select and copy manually."));
      return;
    }
    try {
      await navigator.clipboard.writeText(value);
      setCopiedTarget(target);
      if (copyTimer.current) clearTimeout(copyTimer.current);
      copyTimer.current = setTimeout(() => setCopiedTarget((cur) => (cur === target ? null : cur)), 2000);
    } catch {
      showToast("warn", t("Copy unavailable. Select and copy manually."));
    }
  };

  const handleReload = useCallback(() => load(), [load]);

  const handleStateChange = useCallback(
    (updater: (prev: AccountSecurityState) => AccountSecurityState) => {
      setState((prev) => (prev ? updater(prev) : prev));
    },
    [],
  );

  const handleReauthNotice = useCallback(() => {
    setReauthNotice(true);
    onSessionInvalidated?.();
  }, [onSessionInvalidated]);

  const startEnableTwoFactor = async (passwordArg?: string) => {
    if (tfaBusy) return;
    setTfaBusy(true);
    setTfaError(null);
    try {
      const payload = state?.hasPassword ? { password: passwordArg ?? tfaPassword } : {};
      const res = await postSecurity("/api/account/security/two-factor/enable", payload);
      if (
        !isRecord(res) ||
        typeof res.totpURI !== "string" ||
        !Array.isArray(res.backupCodes) ||
        !res.backupCodes.every((c): c is string => typeof c === "string")
      ) {
        throw new Error("unexpected 2fa setup payload");
      }
      setTfaPassword("");
      setSetup({ totpURI: res.totpURI, backupCodes: res.backupCodes });
      setVerifyCode("");
      setTfaPanel("verify");
    } catch (failure) {
      setTfaError(translateSecurityError(failure, t, "Could not start two-factor setup."));
    } finally {
      setTfaBusy(false);
    }
  };

  const submitEnableClick = () => {
    if (!state || tfaBusy) return;
    setTfaError(null);
    setRevealedCodes(null);
    if (state.hasPassword) {
      setTfaPassword("");
      setTfaPanel("enable-password");
      return;
    }
    void startEnableTwoFactor();
  };

  const submitVerifyTwoFactor = async (event: FormEvent) => {
    event.preventDefault();
    if (!setup || tfaBusy) return;
    const cleaned = verifyCode.replace(/\s+/g, "");
    if (!/^\d{6}$/.test(cleaned)) {
      setTfaError(t("Enter a 6-digit authentication code."));
      return;
    }
    setTfaBusy(true);
    setTfaError(null);
    try {
      await postSecurity("/api/account/security/two-factor/verify", { code: cleaned });
      const codes = setup.backupCodes;
      setState((prev) =>
        prev
          ? { ...prev, twoFactorEnabled: true, backupCodesRemaining: codes.length }
          : prev,
      );
      setSetup(null);
      setVerifyCode("");
      setTfaPanel("none");
      setRevealedCodes(codes);
      showToast("ok", t("Two-factor authentication enabled."));
    } catch (failure) {
      setTfaError(translateSecurityError(failure, t, "Could not verify the authentication code."));
    } finally {
      setTfaBusy(false);
    }
  };

  const submitRegenerateBackupCodes = async (event: FormEvent) => {
    event.preventDefault();
    if (!state || tfaBusy) return;
    if (state.hasPassword && !tfaPassword) {
      setTfaError(t("Current password is required."));
      return;
    }
    setTfaBusy(true);
    setTfaError(null);
    try {
      const payload = state.hasPassword ? { password: tfaPassword } : {};
      const res = await postSecurity("/api/account/security/two-factor/backup-codes", payload);
      if (!isRecord(res) || !Array.isArray(res.backupCodes)) {
        throw new Error("unexpected backup codes payload");
      }
      const nextCodes = res.backupCodes.filter((c): c is string => typeof c === "string");
      if (nextCodes.length !== res.backupCodes.length) {
        throw new Error("unexpected backup codes payload");
      }
      setTfaPassword("");
      setTfaPanel("none");
      setRevealedCodes(nextCodes);
      setState((prev) =>
        prev ? { ...prev, backupCodesRemaining: nextCodes.length } : prev,
      );
      showToast("ok", t("New backup codes generated."));
    } catch (failure) {
      setTfaError(translateSecurityError(failure, t, "Could not regenerate backup codes."));
    } finally {
      setTfaBusy(false);
    }
  };

  const submitDisableTwoFactor = async (event: FormEvent) => {
    event.preventDefault();
    if (!state || tfaBusy) return;
    if (state.hasPassword && !tfaPassword) {
      setTfaError(t("Current password is required."));
      return;
    }
    setTfaBusy(true);
    setTfaError(null);
    try {
      const payload = state.hasPassword ? { password: tfaPassword } : {};
      await postSecurity("/api/account/security/two-factor/disable", payload);
      setTfaPassword("");
      setTfaPanel("none");
      setRevealedCodes(null);
      setState((prev) =>
        prev ? { ...prev, twoFactorEnabled: false, backupCodesRemaining: 0 } : prev,
      );
      showToast("ok", t("Two-factor authentication disabled."));
    } catch (failure) {
      setTfaError(translateSecurityError(failure, t, "Could not disable two-factor authentication."));
    } finally {
      setTfaBusy(false);
    }
  };

  const qrMatrix = setup ? encodeQrMatrix(setup.totpURI) : null;
  const manualSecret = setup ? extractSecret(setup.totpURI) : "";
  const passkeyCount = state?.passkeys.length ?? 0;
  const orgLocked = (state?.requiredByWorkspaces.length ?? 0) > 0;
  const hasMfaFactor = Boolean(state?.twoFactorEnabled || passkeyCount > 0);
  const tfaDisableLocked = orgLocked && passkeyCount === 0;
  const passkeyRemoveLocked = orgLocked && !state?.twoFactorEnabled && passkeyCount <= 1;
  const requiredNames = state?.requiredByWorkspaces.map((w) => w.name || w.id).join(", ") ?? "";
  const graceFutureMs = (state?.requiredByWorkspaces ?? []).flatMap((w) => {
    const ms = parseFutureMs(w.enforcementStartsAt);
    return ms === null ? [] : [{ name: w.name || w.id, ms }];
  });
  const earliestGraceMs =
    graceFutureMs.length > 0 ? Math.min(...graceFutureMs.map((entry) => entry.ms)) : null;
  const earliestGraceDate =
    earliestGraceMs !== null ? new Date(earliestGraceMs).toLocaleDateString() : null;
  const graceWorkspaceNames = graceFutureMs.map((entry) => entry.name).join(", ");

  return (
    <main className="px-4 lg:px-8 py-5 min-w-0 max-w-3xl">
      <header>
        <h1 className="text-section font-semibold text-ink-100">{t("Security")}</h1>
        <p className="mt-1 text-secondary text-ink-400">
          {t("Manage your password, passkeys, and two-factor authentication.")}
        </p>
      </header>

      {reauthNotice && (
        <div role="status" className="security-banner security-banner-warn">
          {t("Your password changed. Because a workspace requires two-factor authentication, sign in again to continue.")}
        </div>
      )}

      {loading && !state && (
        <p role="status" className="mt-7 text-secondary text-ink-400">
          {t("Loading security settings…")}
        </p>
      )}

      {!loading && loadError && !state && (
        <div className="mt-7 flex flex-wrap items-center justify-between gap-3 rounded-lg border border-ink-700 p-5">
          <p role="alert" className="security-error">{loadError}</p>
          <Button onClick={() => void load()}>{t("Retry")}</Button>
        </div>
      )}

      {state && (
        <div className="mt-7">
          <SecurityPasswordSection
            sectionId={`${id}-password`}
            state={state}
            resetSeq={resetSeq}
            onReload={handleReload}
            onStateChange={handleStateChange}
            onReauthNotice={handleReauthNotice}
            showToast={showToast}
          />

          <SecurityPasskeysSection
            sectionId={`${id}-passkeys`}
            state={state}
            passkeyRemoveLocked={passkeyRemoveLocked}
            resetSeq={resetSeq}
            onReload={handleReload}
            onStateChange={handleStateChange}
            showToast={showToast}
          />

          <section className="security-section" aria-labelledby={`${id}-tfa`}>
            <div className="security-row-head">
              <div className="security-row-meta">
                <h2 id={`${id}-tfa`} className="text-cardtitle font-medium text-ink-100">
                  {t("Two-factor authentication")}
                </h2>
                <div className="security-status-line">
                  <span className={`security-chip ${state.twoFactorEnabled ? "security-chip-ok" : ""}`}>
                    {t(state.twoFactorEnabled ? "Enabled" : "Not enabled")}
                  </span>
                  {state.twoFactorEnabled && (
                    <span className="text-label text-ink-400">
                      {state.backupCodesRemaining === 1
                        ? t("1 backup code remaining")
                        : formatTemplate(t("{count} backup codes remaining"), {
                            "{count}": String(state.backupCodesRemaining),
                          })}
                    </span>
                  )}
                </div>
                <p className="mt-1.5 text-label leading-relaxed text-ink-400">
                  {t("Require a 6-digit code from your authenticator app when signing in.")}
                </p>
                {tfaDisableLocked && (
                  <p className="mt-1.5 text-label text-ink-300">
                    {formatTemplate(t("Required by workspace policy ({names})."), {
                      "{names}": requiredNames,
                    })}
                  </p>
                )}
                {!hasMfaFactor && orgLocked && (
                  <div role="status" className="security-banner security-banner-warn">
                    {earliestGraceDate && graceWorkspaceNames
                      ? formatTemplate(
                          t(
                            "2FA enrollment required by {date} for: {workspaces}. Set up two-factor authentication now to keep access.",
                          ),
                          {
                            "{date}": earliestGraceDate,
                            "{workspaces}": graceWorkspaceNames,
                          },
                        )
                      : formatTemplate(
                          t("2FA is required for: {workspaces}. Enable two-factor authentication to keep access."),
                          { "{workspaces}": requiredNames },
                        )}
                  </div>
                )}
                {state.twoFactorEnabled && state.backupCodesRemaining <= 2 && (
                  <div role="status" className="security-banner security-banner-warn">
                    {state.backupCodesRemaining === 1
                      ? t("Only 1 backup code left. Regenerate a fresh set and store them safely so you do not get locked out.")
                      : formatTemplate(
                          t(
                            "Only {count} backup codes left. Regenerate a fresh set and store them safely so you do not get locked out.",
                          ),
                          { "{count}": String(state.backupCodesRemaining) },
                        )}
                  </div>
                )}
              </div>

              {!state.twoFactorEnabled && tfaPanel === "none" && (
                <Button variant="primary" loading={tfaBusy} onClick={submitEnableClick}>
                  {t("Enable two-factor authentication")}
                </Button>
              )}

              {state.twoFactorEnabled && tfaPanel === "none" && (
                <div className="security-actions">
                  <Button
                    onClick={() => {
                      setTfaError(null);
                      setRevealedCodes(null);
                      setTfaPassword("");
                      setTfaPanel("regen");
                    }}
                  >
                    {t("Regenerate backup codes")}
                  </Button>
                  <Button
                    variant="danger"
                    disabled={tfaDisableLocked}
                    title={
                      tfaDisableLocked
                        ? formatTemplate(t("Required by workspace policy ({names})."), {
                            "{names}": requiredNames,
                          })
                        : undefined
                    }
                    onClick={() => {
                      if (tfaDisableLocked) return;
                      setTfaError(null);
                      setRevealedCodes(null);
                      setTfaPassword("");
                      setTfaPanel("disable");
                    }}
                  >
                    {t("Disable")}
                  </Button>
                </div>
              )}
            </div>

            {tfaPanel === "none" && tfaError && (
              <p role="alert" className="security-error mt-3">
                {tfaError}
              </p>
            )}

            {tfaPanel === "enable-password" && (
              <form noValidate
                className="security-panel"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (!tfaPassword) {
                    setTfaError(t("Current password is required."));
                    return;
                  }
                  void startEnableTwoFactor(tfaPassword);
                }}
              >
                <div className="security-field">
                  <label htmlFor={`${id}-enable-pw`} className="text-label text-ink-300">
                    {t("Confirm your password to set up two-factor authentication")}
                  </label>
                  <input
                    id={`${id}-enable-pw`}
                    type="password"
                    autoComplete="current-password"
                    value={tfaPassword}
                    onChange={(e) => setTfaPassword(e.target.value)}
                    className="field w-full"
                    disabled={tfaBusy}
                  />
                </div>
                {tfaError && (
                  <p role="alert" className="security-error">
                    {tfaError}
                  </p>
                )}
                <div className="security-actions">
                  <Button type="submit" variant="primary" loading={tfaBusy}>
                    {t("Continue")}
                  </Button>
                  <Button
                    variant="ghost"
                    disabled={tfaBusy}
                    onClick={() => {
                      setTfaPassword("");
                      setTfaError(null);
                      setTfaPanel("none");
                    }}
                  >
                    {t("Cancel")}
                  </Button>
                </div>
              </form>
            )}

            {tfaPanel === "verify" && setup && (
              <form noValidate className="security-panel" onSubmit={submitVerifyTwoFactor}>
                <p className="text-secondary text-ink-200">
                  {t("Scan this QR code with your authenticator app, or enter the setup key manually.")}
                </p>
                <div className="security-qr-wrap">
                  {qrMatrix && (
                    <div className="security-qr-frame">
                      <svg
                        viewBox={`-4 -4 ${qrMatrix.size + 8} ${qrMatrix.size + 8}`}
                        width={168}
                        height={168}
                        role="img"
                        aria-label={t("Authenticator QR code")}
                        shapeRendering="crispEdges"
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
                  )}
                  <div className="security-secret-box">
                    <span className="text-label text-ink-400">{t("Manual setup key")}</span>
                    <code className="security-secret-code">{manualSecret}</code>
                    <div className="security-actions">
                      <Button
                        size="sm"
                        onClick={() => void copyText(manualSecret, "secret")}
                        disabled={!manualSecret}
                      >
                        {t(copiedTarget === "secret" ? "Copied" : "Copy key")}
                      </Button>
                    </div>
                  </div>
                </div>

                <div className="security-field">
                  <label htmlFor={`${id}-verify-code`} className="text-label text-ink-300">
                    {t("Authentication code")}
                  </label>
                  <input
                    id={`${id}-verify-code`}
                    type="text"
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    maxLength={6}
                    value={verifyCode}
                    onChange={(e) => setVerifyCode(e.target.value.replace(/\D/g, "").slice(0, 6))}
                    placeholder="123456"
                    className="field num w-40"
                    disabled={tfaBusy}
                  />
                </div>

                {tfaError && (
                  <p role="alert" className="security-error">
                    {tfaError}
                  </p>
                )}

                <div className="security-actions">
                  <Button type="submit" variant="primary" loading={tfaBusy}>
                    {t("Verify and enable")}
                  </Button>
                  <Button
                    variant="ghost"
                    disabled={tfaBusy}
                    onClick={() => {
                      setSetup(null);
                      setVerifyCode("");
                      setTfaError(null);
                      setTfaPanel("none");
                    }}
                  >
                    {t("Cancel")}
                  </Button>
                </div>
              </form>
            )}

            {tfaPanel === "regen" && (
              <form noValidate className="security-panel" onSubmit={submitRegenerateBackupCodes}>
                <p className="text-secondary text-ink-200">
                  {t("Generating new backup codes invalidates all unused previous codes.")}
                </p>
                {state.hasPassword && (
                  <div className="security-field">
                    <label htmlFor={`${id}-regen-pw`} className="text-label text-ink-300">
                      {t("Current password")}
                    </label>
                    <input
                      id={`${id}-regen-pw`}
                      type="password"
                      autoComplete="current-password"
                      value={tfaPassword}
                      onChange={(e) => setTfaPassword(e.target.value)}
                      className="field w-full"
                      disabled={tfaBusy}
                    />
                  </div>
                )}
                {tfaError && (
                  <p role="alert" className="security-error">
                    {tfaError}
                  </p>
                )}
                <div className="security-actions">
                  <Button type="submit" variant="primary" loading={tfaBusy}>
                    {t("Generate new codes")}
                  </Button>
                  <Button
                    variant="ghost"
                    disabled={tfaBusy}
                    onClick={() => {
                      setTfaPassword("");
                      setTfaError(null);
                      setTfaPanel("none");
                    }}
                  >
                    {t("Cancel")}
                  </Button>
                </div>
              </form>
            )}

            {tfaPanel === "disable" && (
              <form noValidate className="security-panel" onSubmit={submitDisableTwoFactor}>
                <p className="text-secondary text-ink-200">
                  {t("Disabling two-factor authentication removes authenticator and backup-code protection from your account.")}
                </p>
                {state.hasPassword && (
                  <div className="security-field">
                    <label htmlFor={`${id}-disable-pw`} className="text-label text-ink-300">
                      {t("Current password")}
                    </label>
                    <input
                      id={`${id}-disable-pw`}
                      type="password"
                      autoComplete="current-password"
                      value={tfaPassword}
                      onChange={(e) => setTfaPassword(e.target.value)}
                      className="field w-full"
                      disabled={tfaBusy}
                    />
                  </div>
                )}
                {tfaError && (
                  <p role="alert" className="security-error">
                    {tfaError}
                  </p>
                )}
                <div className="security-actions">
                  <Button type="submit" variant="danger" loading={tfaBusy}>
                    {t("Disable two-factor authentication")}
                  </Button>
                  <Button
                    variant="ghost"
                    disabled={tfaBusy}
                    onClick={() => {
                      setTfaPassword("");
                      setTfaError(null);
                      setTfaPanel("none");
                    }}
                  >
                    {t("Cancel")}
                  </Button>
                </div>
              </form>
            )}

            {revealedCodes && (
              <div className="security-panel" role="region" aria-label={t("Backup codes")}>
                <div>
                  <h3 className="text-secondary font-semibold text-ink-100">{t("Save your backup codes")}</h3>
                  <p className="mt-1 text-label text-ink-400">
                    {t("Store these one-time recovery codes somewhere safe. Each code can be used once if you lose access to your authenticator app.")}
                  </p>
                </div>
                <ul className="security-backup-grid">
                  {revealedCodes.map((code) => (
                    <li key={code}>{code}</li>
                  ))}
                </ul>
                <div className="security-actions">
                  <Button
                    size="sm"
                    onClick={() => void copyText(revealedCodes.join("\n"), "codes")}
                  >
                    {t(copiedTarget === "codes" ? "Copied" : "Copy codes")}
                  </Button>
                  <Button
                    size="sm"
                    onClick={() =>
                      downloadBackupCodes(
                        revealedCodes,
                        t("Cadence two-factor recovery backup codes"),
                      )
                    }
                  >
                    {t("Download .txt")}
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    onClick={() => {
                      setRevealedCodes(null);
                      setCopiedTarget(null);
                    }}
                  >
                    {t("Done")}
                  </Button>
                </div>
              </div>
            )}
          </section>

          {isOwner && orgPolicy !== null && (
            <WorkspaceTwoFactorPolicy
              detail={orgPolicy}
              idPrefix={id}
              onSavePolicy={putWorkspacePolicy}
              onReloadPolicy={() => readWorkspacePolicy()}
              onPolicyUpdated={setOrgPolicy}
              onRefreshSecurity={async () => {
                setState(await readSecurity());
              }}
              onToast={showToast}
              translateError={(err, fallback) => translateSecurityError(err, t, fallback)}
            />
          )}
        </div>
      )}

      <Toast msg={toast} />
    </main>
  );
}
