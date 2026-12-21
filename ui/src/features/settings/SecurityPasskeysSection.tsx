import { useEffect, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import type { ToastMsg } from "../../ui/Toast";
import ConfirmDialog from "../app-shell/shared/ConfirmDialog";
import PasskeyLabelModal, { PasskeyKindIcon } from "./PasskeyLabelModal";
import { createPasskeyCredential, isCancelledWebAuthnError, isPasskeySupported } from "./passkeyWebAuthn";
import {
  formatMetaDate,
  isRecord,
  parsePasskeys,
  postSecurity,
  translateSecurityError,
  type AccountSecurityState,
  type UserPasskey,
} from "./securityApi";
import { formatTemplate } from "./WorkspaceTwoFactorPolicy";

/** Passkeys list, registration, rename, and removal section (plus modals) in Settings → Security. */
export default function SecurityPasskeysSection({
  sectionId,
  state,
  passkeyRemoveLocked,
  resetSeq,
  onReload,
  onStateChange,
  showToast,
}: {
  sectionId: string;
  state: AccountSecurityState;
  passkeyRemoveLocked: boolean;
  resetSeq: number;
  onReload: () => Promise<void>;
  onStateChange?: (updater: (prev: AccountSecurityState) => AccountSecurityState) => void;
  showToast: (kind: ToastMsg["kind"], text: string) => void;
}) {
  const t = useTranslate();
  const [passkeyBusy, setPasskeyBusy] = useState(false);
  const [passkeyModal, setPasskeyModal] = useState<{ mode: "added" | "rename"; passkey: UserPasskey } | null>(null);
  const [passkeyModalBusy, setPasskeyModalBusy] = useState(false);
  const [passkeyModalError, setPasskeyModalError] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<UserPasskey | null>(null);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [passkeyError, setPasskeyError] = useState<string | null>(null);

  useEffect(() => {
    if (resetSeq === 0) return;
    setPasskeyBusy(false);
    setPasskeyModal(null);
    setPasskeyModalBusy(false);
    setPasskeyModalError(null);
    setRemoveTarget(null);
    setRevokingId(null);
    setPasskeyError(null);
  }, [resetSeq]);

  const startAddPasskey = async () => {
    if (passkeyBusy || revokingId !== null || passkeyModalBusy) return;
    if (!isPasskeySupported()) {
      setPasskeyError(t("Passkeys are not supported in this browser."));
      return;
    }
    setPasskeyBusy(true);
    setPasskeyError(null);
    try {
      const start = await postSecurity("/api/account/security/passkeys/register/options", {});
      if (!isRecord(start) || typeof start.challengeId !== "string" || !start.challengeId || !start.options) {
        throw new Error("unexpected passkey options response");
      }
      const credential = await createPasskeyCredential(start.options);
      const created = await postSecurity(
        "/api/account/security/passkeys/register/verify",
        {
          challengeId: start.challengeId,
          credential,
        },
      );
      const [parsed] = parsePasskeys([created]);
      if (parsed) {
        if (onStateChange) {
          onStateChange((prev) => ({ ...prev, passkeys: [parsed, ...prev.passkeys] }));
        } else {
          await onReload();
        }
        setPasskeyModalError(null);
        setPasskeyModal({ mode: "added", passkey: parsed });
      } else {
        await onReload();
      }
      showToast("ok", t("Passkey added."));
    } catch (failure) {
      if (isCancelledWebAuthnError(failure)) {
        return;
      }
      setPasskeyError(translateSecurityError(failure, t, "Could not register passkey."));
    } finally {
      setPasskeyBusy(false);
    }
  };

  const submitRenamePasskey = async (label: string) => {
    if (!passkeyModal || passkeyModalBusy) return;
    const credentialId = passkeyModal.passkey.credentialId;
    setPasskeyModalBusy(true);
    setPasskeyModalError(null);
    try {
      const updatedRaw = await postSecurity("/api/account/security/passkeys/rename", {
        credentialId,
        label,
      });
      const [parsed] = parsePasskeys([updatedRaw]);
      if (onStateChange) {
        onStateChange((prev) => ({
          ...prev,
          passkeys: prev.passkeys.map((item) =>
            item.credentialId === credentialId ? (parsed ?? { ...item, label }) : item,
          ),
        }));
      } else {
        await onReload();
      }
      setPasskeyModal(null);
      showToast("ok", t("Passkey renamed."));
    } catch (failure) {
      setPasskeyModalError(translateSecurityError(failure, t, "Could not rename passkey."));
    } finally {
      setPasskeyModalBusy(false);
    }
  };

  const submitRemovePasskey = async (credentialId: string) => {
    if (revokingId !== null) return;
    setRevokingId(credentialId);
    setPasskeyError(null);
    try {
      await postSecurity("/api/account/security/passkeys/revoke", { credentialId });
      if (onStateChange) {
        onStateChange((prev) => ({
          ...prev,
          passkeys: prev.passkeys.filter((item) => item.credentialId !== credentialId),
        }));
      } else {
        await onReload();
      }
      setRemoveTarget(null);
      showToast("ok", t("Passkey removed."));
    } catch (failure) {
      setRemoveTarget(null);
      if (failure instanceof ApiError && failure.code === "two_factor_required_by_org") {
        setPasskeyError(
          t(
            "At least one passkey or authenticator app is required by workspace policy before removing this passkey.",
          ),
        );
      } else {
        setPasskeyError(translateSecurityError(failure, t, "Could not remove passkey."));
      }
    } finally {
      setRevokingId(null);
    }
  };

  const passkeys = state.passkeys;
  const passkeyCount = passkeys.length;

  return (
    <>
      <section className="security-section" aria-labelledby={sectionId}>
        <div className="security-row-head">
          <div className="security-row-meta">
            <h2 id={sectionId} className="text-cardtitle font-medium text-ink-100">
              {t("Passkeys")}
            </h2>
            <div className="security-status-line">
              <span className={`security-chip ${passkeyCount > 0 ? "security-chip-ok" : ""}`}>
                {passkeyCount === 0
                  ? t("None registered")
                  : passkeyCount === 1
                    ? t("1 registered")
                    : formatTemplate(t("{count} registered"), {
                        "{count}": String(passkeyCount),
                      })}
              </span>
            </div>
            <p className="mt-1.5 text-label leading-relaxed text-ink-400">
              {t("Sign in faster with Face ID, Touch ID, or a hardware security key.")}
            </p>
          </div>
          <Button
            variant={passkeyCount === 0 ? "primary" : undefined}
            loading={passkeyBusy}
            disabled={passkeyBusy || revokingId !== null || passkeyModalBusy}
            onClick={() => void startAddPasskey()}
          >
            {passkeyBusy ? t("Waiting for passkey…") : t("Add passkey")}
          </Button>
        </div>

        {passkeyError && (
          <p role="alert" className="security-error mt-3">
            {passkeyError}
          </p>
        )}

        {passkeys.length === 0 ? (
          <div className="security-passkey-empty">
            <span className="security-passkey-icon">
              <PasskeyKindIcon transports={[]} backedUp={true} />
            </span>
            <span>
              {t(
                "No passkeys added yet. Click “Add passkey” to save one with Touch ID, Face ID, or a security key.",
              )}
            </span>
          </div>
        ) : (
          <ul className="security-passkey-list">
            {passkeys.map((item) => (
              <li key={item.credentialId} className="security-passkey-item">
                <div className="security-passkey-main">
                  <span className="security-passkey-icon">
                    <PasskeyKindIcon transports={item.transports} backedUp={item.backedUp} />
                  </span>
                  <div className="security-row-meta">
                    <div className="security-status-line">
                      <span className="text-secondary font-medium text-ink-100">{item.label}</span>
                      {item.backedUp !== null && (
                        <span className="security-chip">
                          {t(item.backedUp ? "Synced" : "This device")}
                        </span>
                      )}
                    </div>
                    <p className="security-passkey-meta">
                      {formatTemplate(t("Added {date}"), {
                        "{date}": formatMetaDate(item.createdAt),
                      })}
                      {item.lastUsedAt
                        ? ` · ${formatTemplate(t("Last used {date}"), {
                            "{date}": formatMetaDate(item.lastUsedAt),
                          })}`
                        : ""}
                    </p>
                  </div>
                </div>
                <div className="security-passkey-actions">
                  <Button
                    size="sm"
                    disabled={passkeyBusy || revokingId !== null || passkeyModalBusy}
                    onClick={() => {
                      setPasskeyError(null);
                      setPasskeyModalError(null);
                      setPasskeyModal({ mode: "rename", passkey: item });
                    }}
                  >
                    {t("Rename")}
                  </Button>
                  <Button
                    variant="danger"
                    size="sm"
                    disabled={passkeyRemoveLocked || revokingId !== null || passkeyBusy}
                    loading={revokingId === item.credentialId}
                    onClick={() => {
                      setPasskeyError(null);
                      setRemoveTarget(item);
                    }}
                  >
                    {t("Remove")}
                  </Button>
                </div>
              </li>
            ))}
          </ul>
        )}

        {passkeyRemoveLocked && passkeys.length > 0 && (
          <p className="mt-2 text-label text-ink-400">
            {t(
              "Keep a passkey registered or enable an authenticator app while workspace policy requires two-factor authentication.",
            )}
          </p>
        )}
      </section>

      {passkeyModal && (
        <PasskeyLabelModal
          mode={passkeyModal.mode}
          passkey={passkeyModal.passkey}
          pending={passkeyModalBusy}
          error={passkeyModalError}
          onSave={submitRenamePasskey}
          onClose={() => {
            if (!passkeyModalBusy) {
              setPasskeyModal(null);
              setPasskeyModalError(null);
            }
          }}
        />
      )}

      {removeTarget && (
        <ConfirmDialog
          title={formatTemplate(t("Remove “{name}”?"), { "{name}": removeTarget.label })}
          body={t(
            "You will no longer be able to sign in with this passkey. If it is stored on your device or password manager, you may also want to remove it there.",
          )}
          confirmLabel={t("Remove passkey")}
          confirmVariant="danger"
          role="alertdialog"
          initialFocus="cancel"
          pending={revokingId === removeTarget.credentialId}
          error={null}
          onConfirm={() => void submitRemovePasskey(removeTarget.credentialId)}
          onCancel={() => {
            if (revokingId === null) setRemoveTarget(null);
          }}
        />
      )}
    </>
  );
}
