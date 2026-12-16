import { useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";

export type PasskeyModalTarget = {
  credentialId: string;
  label: string;
  backedUp: boolean | null;
  transports: string[];
};

export function PasskeyKindIcon({ transports, backedUp }: { transports: string[]; backedUp: boolean | null }) {
  const isHardware =
    backedUp === false &&
    transports.some((item) => item === "usb" || item === "nfc" || item === "ble");
  if (isHardware) {
    return (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <rect x="7" y="3" width="10" height="14" rx="2" />
        <path d="M9 17v4h6v-4" />
        <circle cx="12" cy="10" r="1.5" />
      </svg>
    );
  }
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <circle cx="9.5" cy="7.5" r="3.5" />
      <path d="M3 19.5a6.5 6.5 0 0 1 11.4-4.2" />
      <path d="m16 14 2 2 4-4" />
    </svg>
  );
}

/** Accessible post-create confirmation and row rename modal for user passkeys. */
export default function PasskeyLabelModal({
  mode,
  passkey,
  pending,
  error,
  onSave,
  onClose,
}: {
  mode: "added" | "rename";
  passkey: PasskeyModalTarget;
  pending: boolean;
  error: string | null;
  onSave: (label: string) => void | Promise<void>;
  onClose: () => void;
}) {
  const t = useTranslate();
  const inputId = useId();
  const titleId = useId();
  const [draft, setDraft] = useState(passkey.label);
  const dialogRef = useRef<HTMLElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    setDraft(passkey.label);
  }, [passkey.credentialId, passkey.label, mode]);

  useEffect(() => {
    const active = document.activeElement;
    openerRef.current = active instanceof HTMLElement ? active : null;
    inputRef.current?.focus();
    inputRef.current?.select();
    return () => {
      const opener = openerRef.current;
      if (opener?.isConnected) opener.focus();
    };
  }, []);

  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key === "Escape" && !pending) {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }
    if (event.key !== "Tab" || !dialogRef.current) return;
    const focusables = Array.from(
      dialogRef.current.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    );
    if (focusables.length === 0) return;
    const first = focusables[0]!;
    const last = focusables[focusables.length - 1]!;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || active === dialogRef.current) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || active === dialogRef.current) {
      event.preventDefault();
      first.focus();
    }
  };

  const trimmed = draft.trim().slice(0, 80);
  const isEdited = trimmed.length > 0 && trimmed !== passkey.label.trim();

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (pending) return;
    if (mode === "added" && (!trimmed || trimmed === passkey.label.trim())) {
      onClose();
      return;
    }
    if (!trimmed) return;
    void onSave(trimmed);
  };

  const title = mode === "added" ? t("Passkey added") : t("Rename passkey");

  return (
    <div className="s-confirm-wrap" role="presentation">
      <div className="s-confirm-scrim" onClick={() => !pending && onClose()} />
      <section
        ref={dialogRef}
        tabIndex={-1}
        className="card s-confirm security-passkey-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onKeyDown={handleKeyDown}
      >
        <div className="security-modal-head">
          <div
            className={`security-modal-badge ${mode === "added" ? "security-modal-badge-ok" : "security-modal-badge-info"}`}
            aria-hidden="true"
          >
            {mode === "added" ? (
              <svg
                width="18"
                height="18"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2.2"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <polyline points="20 6 9 17 4 12" />
              </svg>
            ) : (
              <PasskeyKindIcon transports={passkey.transports} backedUp={passkey.backedUp} />
            )}
          </div>
          <div className="min-w-0">
            <h3 id={titleId} className="text-cardtitle font-medium text-ink-100">
              {title}
            </h3>
            <p className="mt-1 text-label text-ink-400">
              {mode === "added"
                ? t("You can now sign in with this passkey on Cadence.")
                : t("Update how this passkey appears in your security settings.")}
            </p>
          </div>
        </div>

        {mode === "added" && passkey.backedUp !== null && (
          <div className="security-status-line">
            <span className="security-chip security-chip-ok">
              {t(passkey.backedUp ? "Synced" : "This device")}
            </span>
          </div>
        )}

        <form noValidate className="grid gap-3" onSubmit={handleSubmit}>
          <div className="security-field">
            <label htmlFor={inputId} className="text-label text-ink-200">
              {t("Passkey name")}
            </label>
            <input
              id={inputId}
              ref={inputRef}
              type="text"
              maxLength={80}
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              className="field w-full"
              disabled={pending}
            />
            {mode === "added" && (
              <p className="text-micro text-ink-500">
                {t("Detected automatically from your authenticator. Rename it anytime.")}
              </p>
            )}
          </div>

          {error && (
            <p role="alert" className="security-error">
              {error}
            </p>
          )}

          <div className="s-toolbar">
            {mode === "rename" && (
              <Button size="sm" variant="ghost" disabled={pending} onClick={onClose}>
                {t("Cancel")}
              </Button>
            )}
            <Button
              type="submit"
              size="sm"
              variant="primary"
              loading={pending}
              disabled={pending || (mode === "rename" && !trimmed)}
            >
              {mode === "added" ? (isEdited ? t("Save name") : t("Done")) : t("Save")}
            </Button>
          </div>
        </form>
      </section>
    </div>
  );
}
