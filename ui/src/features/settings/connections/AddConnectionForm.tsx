import { useId } from "react";
import { useTranslate } from "../../../lib/locale";
import type { Connection, ConnectionProvider } from "../../../lib/types";
import Button from "../../../ui/Button";
import { IconWarning } from "../../../ui/icons";
import { capabilityWords, serviceLabel } from "../connectionsView";
import { AddConnectionProviderFields } from "./AddConnectionProviderFields";
import { useAddConnectionForm } from "./useAddConnectionForm";

/** Enroll a scoped token or SMTP sender for a supported provider. The
 *  credential clears the moment the request settles. When `preset`
 *  pins the provider (the dedicated `/new/<provider>` page) the
 *  redundant Service dropdown is omitted (`hideProviderPicker`) and the
 *  heading comes from the page, not this card. */
export function AddConnection({
  providers,
  existing,
  preset,
  hideProviderPicker = false,
  submitLabel,
  onClose,
  onAdded,
}: {
  providers: ConnectionProvider[];
  existing: Connection[];
  preset?: string | null;
  /** Pinned presentation: omit the Service dropdown — the page names the service. */
  hideProviderPicker?: boolean;
  /** Primary action label — "Add connection" on the generic card. */
  submitLabel?: string;
  onClose: () => void;
  onAdded: (id: string) => void;
}) {
  const t = useTranslate();
  const providerId = useId();
  const accountId = useId();
  const tokenId = useId();
  const {
    protectedOnly,
    candidates,
    provider,
    chosen,
    hint,
    bothShapes,
    smtpShape,
    method,
    methodPending,
    smtpPreset,
    smtp,
    setSmtp,
    customSmtp,
    account,
    setAccount,
    token,
    setToken,
    scopePicks,
    acceptRisk,
    setAcceptRisk,
    riskNeeded,
    busy,
    error,
    unavailable,
    cannotSubmit,
    primaryLabel,
    chooseProvider,
    chooseMethod,
    choosePreset,
    toggleScope,
    submit,
    protectedEnroll,
  } = useAddConnectionForm({ providers, preset, submitLabel, onAdded });

  return (
    <section className={hideProviderPicker ? "min-w-0" : "card px-4 py-3.5 min-w-0"} aria-label={t("add connection")}>
      {!hideProviderPicker && (
        <h2 className="text-cardtitle font-medium text-ink-100">
          {chosen ? `Set up ${chosen.provider}` : t("Add connection")}
        </h2>
      )}
      {candidates.length === 0 ? (
        <p className="text-label text-ink-400 mt-2 break-words">
          {t("No provider currently offers enrollment.")} {existing.length > 0 && (
            <>{t("Existing connections are listed below.")}</>
          )}
        </p>
      ) : (
        <form noValidate
          className="mt-2 space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          {!hideProviderPicker && (
            <div>
              <label htmlFor={providerId} className="text-label font-medium text-ink-200">{t("Service")}</label>
              <select
                id={providerId}
                value={provider}
                onChange={(e) => chooseProvider(e.target.value)}
                className="field w-full mt-1"
                disabled={busy}
              >
                {provider === "" && (
                  <option value="" disabled>{t("Choose a service…")}</option>
                )}
                {unavailable && (
                  <option value={provider}>{t("{provider} — unavailable now").replace("{provider}", () => String(provider ?? ""))}</option>
                )}
                {candidates.map((p) => (
                  <option key={p.provider} value={p.provider}>
                    {serviceLabel(p.provider)}
                    {capabilityWords(p) ? ` — ${capabilityWords(p)}` : ""}
                  </option>
                ))}
              </select>
              {provider === "" && (
                <p className="text-micro text-ink-500 mt-1 break-words">{t("Choose a service to connect.")}</p>
              )}
            </div>
          )}
          {unavailable && (
            <p className="text-micro text-warn mt-1 break-words" role="alert">{t("That service is no longer available — pick another service to connect, or cancel. Nothing typed here can go to a different service.")}</p>
          )}
          {provider === "" || unavailable ? null : (
            <>
              {bothShapes && (
                <div role="group" aria-label={t("How to connect")} className="flex flex-wrap gap-2">
                  <Button
                    size="sm"
                    variant={method === "token" ? "primary" : "secondary"}
                    aria-pressed={method === "token"}
                    disabled={busy}
                    onClick={() => chooseMethod("token")}
                  >{t("API token")}</Button>
                  <Button
                    size="sm"
                    variant={method === "smtp" ? "primary" : "secondary"}
                    aria-pressed={method === "smtp"}
                    disabled={busy}
                    onClick={() => chooseMethod("smtp")}
                  >{t("Email (SMTP)")}</Button>
                </div>
              )}
              {methodPending && (
                <p className="text-micro text-ink-500 break-words">
                  {t("Choose how to connect {serviceLabel} — a scoped API token, or an SMTP sender.").replace("{serviceLabel}", () => serviceLabel(provider))}</p>
              )}
              {!methodPending && protectedOnly && (
                <div className="card px-3 py-2.5 space-y-2" data-protected-enroll>
                  <p className="text-label font-medium text-ink-200">{t("Protected enrollment")}</p>
                  <p className="text-micro text-ink-500 break-words">
                    {t("This protected profile collects the account handle, SMTP transport and credential on the separately served trusted entry page, then sends them once to protected custody. Nothing is typed on this board.")}
                  </p>
                  <div className="flex flex-wrap gap-2">
                    <Button
                      type="button"
                      variant="primary"
                      size="sm"
                      onClick={protectedEnroll}
                      loading={busy}
                      disabled={busy}
                    >
                      {t("Continue on secure entry…")}
                    </Button>
                  </div>
                </div>
              )}
              {!methodPending && !protectedOnly && (
                <AddConnectionProviderFields
                  provider={provider}
                  accountId={accountId}
                  tokenId={tokenId}
                  smtpShape={smtpShape}
                  smtpPreset={smtpPreset}
                  smtp={smtp}
                  setSmtp={setSmtp}
                  customSmtp={customSmtp}
                  account={account}
                  setAccount={setAccount}
                  token={token}
                  setToken={setToken}
                  hint={hint}
                  scopePicks={scopePicks}
                  busy={busy}
                  choosePreset={choosePreset}
                  toggleScope={toggleScope}
                />
              )}
            </>
          )}
          {/* CAD-1013: the storage consent stays collapsed while it is
             optional. When the daemon reports custody_unprotected it
             moves inline above Save so the required consent is visible
             at the point of action — and it is never pre-selected. */}
          {!riskNeeded && (
            <details className="text-label">
              <summary className="cursor-pointer select-none text-ink-400">{t("Advanced: custody risk acceptance")}</summary>
              <label className="flex items-start gap-2 text-ink-300 mt-2">
                <input
                  type="checkbox"
                  checked={acceptRisk}
                  onChange={(e) => setAcceptRisk(e.target.checked)}
                  disabled={busy}
                  className="mt-0.5"
                />
                <span>{t("This server cannot isolate saved credentials from agents using the same system account. I accept storing this credential here. Leave this off unless you knowingly accept it — it is never pre-selected.")}</span>
              </label>
            </details>
          )}
          {error && (
            <p className="text-label text-fail break-words" role="alert">
              {t(error)}
            </p>
          )}
          {riskNeeded && (
            <div
              className="conn-risk text-ink-200 border border-warn/40 rounded px-3 py-2 bg-warn/10"
              data-risk-needed
            >
              <div className="conn-risk-title">
                <IconWarning size={14} />
                <strong>{t("Storage consent required")}</strong>
              </div>
              <p className="conn-risk-desc">{t("This server cannot isolate saved SMTP passwords from agents using the same system account.")}</p>
              <label className="flex items-start gap-2">
                <input
                  type="checkbox"
                  checked={acceptRisk}
                  onChange={(e) => setAcceptRisk(e.target.checked)}
                  disabled={busy}
                  className="mt-0.5"
                />
                <span>{t("I accept storing this password here.")}</span>
              </label>
              <p className="conn-risk-hint">{t("This is never pre-selected.")}</p>
            </div>
          )}
          <div className="conn-actions flex flex-wrap gap-2">
            <Button variant="primary" type="submit" loading={busy} disabled={cannotSubmit}>
              {busy ? t("Saving…") : primaryLabel}
            </Button>
            <Button variant="ghost" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
          </div>
        </form>
      )}
      {candidates.length === 0 && (
        <div className="flex flex-wrap gap-2 mt-2">
          <Button variant="ghost" size="sm" onClick={onClose}>{t("Close")}</Button>
        </div>
      )}
    </section>
  );
}
