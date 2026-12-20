import type { Dispatch, SetStateAction } from "react";
import { useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import { PRESETS, portFor, type Preset, type TlsMode } from "../hostedSmtpView";

export interface SmtpDraft {
  host: string;
  port: string;
  tls_mode: TlsMode;
  username: string;
  sender: string;
  sender_name: string;
}

export interface AddConnectionProviderFieldsProps {
  provider: string;
  accountId: string;
  tokenId: string;
  smtpShape: boolean;
  smtpPreset: Preset;
  smtp: SmtpDraft;
  setSmtp: Dispatch<SetStateAction<SmtpDraft>>;
  customSmtp: boolean;
  account: string;
  setAccount: Dispatch<SetStateAction<string>>;
  token: string;
  setToken: Dispatch<SetStateAction<string>>;
  hint: string[];
  scopePicks: Set<string>;
  busy: boolean;
  choosePreset: (preset: Preset) => void;
  toggleScope: (scope: string) => void;
}

export function AddConnectionProviderFields({
  provider,
  accountId,
  tokenId,
  smtpShape,
  smtpPreset,
  smtp,
  setSmtp,
  customSmtp,
  account,
  setAccount,
  token,
  setToken,
  hint,
  scopePicks,
  busy,
  choosePreset,
  toggleScope,
}: AddConnectionProviderFieldsProps) {
  const t = useTranslate();

  return (
    <>
      {smtpShape && (
        <fieldset className="space-y-2">
          <legend className="text-label font-medium text-ink-200">{t("Email provider")}</legend>
          <p className="text-micro text-ink-500 break-words">{t("SMTP server configuration — encrypted submission only.")}</p>
          <div role="group" aria-label={t("Email provider")} className="flex flex-wrap gap-2">
            {PRESETS.map((p) => (
              <Button
                key={p.id}
                variant={p.id === smtpPreset.id ? "primary" : "secondary"}
                aria-pressed={p.id === smtpPreset.id}
                disabled={busy}
                onClick={() => choosePreset(p)}
              >
                {p.label}
              </Button>
            ))}
          </div>
          <p className="text-micro text-ink-500 break-words" data-hint={smtpPreset.id}>
            {smtpPreset.hint}
          </p>
          {smtpPreset.id !== "other" && (
            <p className="text-micro text-ink-500 num break-words" data-server>
              {smtp.host} · {t("port")} {portFor(smtp.tls_mode)} · {smtp.tls_mode === "implicit" ? "SSL/TLS" : "STARTTLS"}
            </p>
          )}
          {smtpPreset.id === "other" && (
            <>
              <div>
                <label htmlFor={`${tokenId}-host`} className="text-label text-ink-300">{t("Mail server")}</label>
                <input
                  id={`${tokenId}-host`}
                  type="text"
                  autoComplete="off"
                  spellCheck={false}
                  value={smtp.host}
                  onChange={(e) => setSmtp((cur) => ({ ...cur, host: e.target.value }))}
                  placeholder="mail.example.com"
                  className="field w-full mt-1"
                  disabled={busy}
                />
              </div>
              <div>
                <label htmlFor={`${tokenId}-tls`} className="text-label text-ink-300">{t("Port & security")}</label>
                <select
                  id={`${tokenId}-tls`}
                  value={smtp.tls_mode}
                  onChange={(e) =>
                    setSmtp((cur) => ({
                      ...cur,
                      tls_mode: e.target.value as TlsMode,
                      port: String(portFor(e.target.value as TlsMode)),
                    }))
                  }
                  className="field w-full mt-1"
                  disabled={busy}
                >
                  <option value="implicit">{t("465 — SSL/TLS")}</option>
                  <option value="starttls">{t("587 — STARTTLS")}</option>
                </select>
              </div>
            </>
          )}
        </fieldset>
      )}
      <fieldset className="space-y-2">
        <legend className="text-label font-medium text-ink-200">{t("Account")}</legend>
        <div>
          <label htmlFor={accountId} className="text-label text-ink-300">
            {smtpShape ? t("Email account name") : t("Account")}
          </label>
          <input
            id={accountId}
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={account}
            onChange={(e) => setAccount(e.target.value)}
            placeholder={
              provider === "agenticos_external"
                ? "ws_…"
                : smtpShape
                  ? "newsletter"
                  : "account name"
            }
            className="field w-full mt-1"
            disabled={busy}
          />
          {provider === "agenticos_external" && (
            <p className="text-micro text-ink-500 mt-1 break-words">
              {t("The exact workspace ID from the device exchange —")} <span className="num">{t("ws_")}</span>
              {t("followed by the lowercase UUID.")}
            </p>
          )}
        </div>
      </fieldset>
      <fieldset className="space-y-2">
        <legend className="text-label font-medium text-ink-200">{t("Credentials")}</legend>
        {!smtpShape && (
          <div>
            <p className="text-label text-ink-300">
              {t("Permissions")}{" "}
              <span className="text-ink-500 font-normal">{t("(declare only what the provider granted)")}</span>
            </p>
            {hint.length === 0 ? (
              <p className="text-micro text-ink-500 mt-1 break-words">{t("This provider declares no reviewed permission scopes — there is nothing to enroll safely.")}</p>
            ) : (
              <div className="mt-1 space-y-1">
                {hint.map((s) => (
                  <label key={s} className="flex items-start gap-2 text-label text-ink-300">
                    <input
                      type="checkbox"
                      checked={scopePicks.has(s)}
                      onChange={() => toggleScope(s)}
                      disabled={busy}
                      className="mt-0.5"
                    />
                    <span className="num">{s}</span>
                  </label>
                ))}
              </div>
            )}
            <p className="text-micro text-ink-500 mt-1 break-words">{t("These declarations select which reviewed capabilities the account enrolls — they do not grant new upstream scopes.")}</p>
          </div>
        )}
        {smtpShape ? (
          <>
            <div>
              <label htmlFor={`${tokenId}-username`} className="text-label text-ink-300">
                {customSmtp ? t("SMTP username") : t("Your email address")}
              </label>
              <input
                id={`${tokenId}-username`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.username}
                onChange={(e) => setSmtp((cur) => ({ ...cur, username: e.target.value }))}
                placeholder={customSmtp ? "smtp username" : "you@yourcompany.com"}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={tokenId} className="text-label text-ink-300">
                {customSmtp ? t("SMTP password") : t("App password")}
              </label>
              <input
                id={tokenId}
                type="password"
                autoComplete="off"
                spellCheck={false}
                value={token}
                onChange={(e) => setToken(e.target.value)}
                className="field w-full mt-1"
                disabled={busy}
              />
              <p className="text-micro text-ink-500 mt-1 break-words">{t("The password travels inside this one request to daemon custody and is cleared from this form afterwards. Never paste a credential anywhere else on this board.")}</p>
            </div>
          </>
        ) : (
          <div>
            <label htmlFor={tokenId} className="text-label text-ink-300">{t("Token")}</label>
            <input
              id={tokenId}
              type="password"
              autoComplete="off"
              spellCheck={false}
              value={token}
              onChange={(e) => setToken(e.target.value)}
              className="field w-full mt-1"
              disabled={busy}
            />
            <p className="text-micro text-ink-500 mt-1 break-words">{t("The token travels inside this one request to daemon custody and is cleared from this form afterwards. Never paste a credential anywhere else on this board.")}</p>
          </div>
        )}
      </fieldset>
      {smtpShape && (
        <fieldset className="space-y-2">
          <legend className="text-label font-medium text-ink-200">{t("Sender")}</legend>
          <div>
            <label htmlFor={`${tokenId}-sender`} className="text-label text-ink-300">{t("Sender address")}</label>
            <input
              id={`${tokenId}-sender`}
              type="text"
              autoComplete="off"
              spellCheck={false}
              value={smtp.sender}
              onChange={(e) => setSmtp((cur) => ({ ...cur, sender: e.target.value }))}
              placeholder="news@example.com"
              className="field w-full mt-1"
              disabled={busy}
            />
          </div>
          <div>
            <label htmlFor={`${tokenId}-sender_name`} className="text-label text-ink-300">{t("Sender name (optional)")}</label>
            <input
              id={`${tokenId}-sender_name`}
              type="text"
              autoComplete="off"
              spellCheck={false}
              value={smtp.sender_name}
              onChange={(e) => setSmtp((cur) => ({ ...cur, sender_name: e.target.value }))}
              className="field w-full mt-1"
              disabled={busy}
            />
          </div>
        </fieldset>
      )}
    </>
  );
}
