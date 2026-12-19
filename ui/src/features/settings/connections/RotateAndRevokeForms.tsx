import { useId, useLayoutEffect, useRef, useState } from "react";
import { api, type ApiError } from "../../../lib/api";
import { connectionLabel } from "../../../lib/connections";
import { useTranslate } from "../../../lib/locale";
import type { Connection } from "../../../lib/types";
import Button from "../../../ui/Button";
import { isAssetPinningProvider } from "../ConnectionAssetPicker";
import {
  isSmtpSender,
  smtpErrorMessage,
  smtpPortTlsError,
  smtpUnreadable,
} from "../connectionsView";
import { connectErrorText } from "../hostedSmtpView";
import { enrollErrorMessage } from "./shared";

/** Replace an enrolled credential. The token clears the moment the request settles. */
export function RotateForm({
  row,
  onDone,
  onClose,
  hostedBoard = false,
}: {
  /** A hosted board replaces the settings whole, so a blank field must send the live value. */
  hostedBoard?: boolean;
  row: Connection;
  onDone: () => void;
  onClose: () => void;
}) {
  const t = useTranslate();
  const tokenId = useId();
  const scopesId = useId();
  const [token, setToken] = useState("");
  const [scopes, setScopes] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // SMTP senders rotate the password under the same identity; the
  // password is primary and the optional server details sit collapsed
  // behind human labels. Blank fields inherit the live custody values;
  // the port/security selector is a PAIRED transport choice — "keep
  // current", or the valid (465 implicit) / (587 STARTTLS) pair — never
  // a raw, independently-editable tls_mode field. SMTP keeps its live
  // scopes (the rotation never narrows or widens them); token providers
  // still expose their own scopes box.
  const isSmtp = isSmtpSender(row);
  // CAD-1064: when the live settings can't be read there is nothing to
  // inherit — the operator re-enters every transport field.
  const unreadable = smtpUnreadable(row);
  // transport: "" = keep the live host/port/tls pairing; otherwise the
  // operator picks a paired submission transport.
  const [smtpTransport, setSmtpTransport] = useState("");
  const [smtp, setSmtp] = useState({ host: "", username: "", sender: "", sender_name: "" });

  const submit = () => {
    if (busy) return;
    const wanted = scopes.split(/[\s,]+/).map((s) => s.trim()).filter(Boolean);
    // SMTP never touches scopes — omitting them preserves the live grant.
    // Token providers only carry a scopes override when one was typed.
    const base = !isSmtp && wanted.length > 0 ? { scopes: wanted } : {};
    // Resolve the effective host/port/tls: a chosen transport pair, else
    // the live custody values, else any typed host.
    const liveHost = row.smtp?.host ?? "";
    const livePort = row.smtp?.port ?? 0;
    const liveTls = row.smtp?.tls_mode ?? "";
    const effHost = smtp.host.trim() !== "" ? smtp.host.trim() : liveHost;
    const effPort = smtpTransport === "" ? livePort : smtpTransport === "implicit" ? 465 : 587;
    const effTls = smtpTransport === "" ? liveTls : smtpTransport;
    const hostChanged = smtp.host.trim() !== "";
    const transportChanged = smtpTransport !== "";
    if (unreadable) {
      const missing =
        smtp.host.trim() === "" ? "server host"
        : smtpTransport === "" ? "port & security"
        : smtp.username.trim() === "" ? "username"
        : smtp.sender.trim() === "" ? "sender address"
        : null;
      if (missing) { setError(`Enter the ${missing} — the saved settings can't be read, so none are kept.`); return; }
    }
    if (isSmtp && (hostChanged || transportChanged)) {
      // Validate the EFFECTIVE inherited host/port/TLS before the request
      // — a changed piece must still form a valid (465 implicit) /
      // (587 starttls) submission against the live or new host.
      const bad = smtpPortTlsError(effHost, String(effPort), effTls);
      if (bad) { setError(bad); return; }
    }
    const senderName = smtp.sender_name.trim() || row.smtp?.sender_name?.trim() || "";
    const body = isSmtp && hostedBoard
      ? {
          secret: token.trim(),
          host: effHost,
          port: effPort,
          tls_mode: effTls,
          username: smtp.username.trim() || (row.smtp?.username ?? ""),
          sender: smtp.sender.trim() || (row.smtp?.sender ?? ""),
          ...(senderName ? { sender_name: senderName } : {}),
        }
      : isSmtp
      ? {
          ...base,
          secret: token.trim(),
          ...(smtp.host.trim() ? { host: smtp.host.trim() } : {}),
          ...(transportChanged ? { port: effPort, tls_mode: effTls } : {}),
          ...(smtp.username.trim() ? { username: smtp.username.trim() } : {}),
          ...(smtp.sender.trim() ? { sender: smtp.sender.trim() } : {}),
          ...(smtp.sender_name.trim() ? { sender_name: smtp.sender_name.trim() } : {}),
        }
      : { ...base, token: token.trim() };
    if (!isSmtp && token.trim() === "") return;
    if (isSmtp && token.trim() === "") {
      setError("Enter the fresh SMTP password — rotation always replaces it.");
      return;
    }
    setBusy(true);
    setError(null);
    api
      .connectionRotate(row.id, body)
      .then(() => {
        onDone();
        onClose();
      })
      // CAD-1013: rotate also carries the fresh SMTP password — same
      // typed-code safe reason, never the raw downstream message.
      .catch((e: ApiError) => setError(hostedBoard ? connectErrorText(e) : enrollErrorMessage(e)))
      .finally(() => {
        // The credential crossed this one request into daemon custody.
        // It must not survive in the form, whatever the outcome.
        setToken("");
        setBusy(false);
      });
  };

  return (
    <form noValidate
      className="mt-3 space-y-2 border-t border-ink-700 pt-3"
      aria-label={t("rotate {connectionLabel}").replace("{connectionLabel}", () => String(connectionLabel(row) ?? ""))}
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <p className="text-label text-ink-300 break-words">
        {t("Replace the credential. The connection keeps its identity and moves to a new revision; re-enrolling the same account later creates a new connection instead.")}
        {isSmtp && (
          <> {t("Rotating an SMTP sender invalidates its installation bindings until the operator rebinds them.")}</>
        )}
      </p>
      <div>
        <label htmlFor={tokenId} className="text-label font-medium text-ink-200">
          {isSmtp ? t("New SMTP password") : t("New token")}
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
      </div>
      {unreadable && smtpErrorMessage(row) && (
        <p className="text-label text-fail break-words" role="alert">{smtpErrorMessage(row)}</p>
      )}
      {isSmtp && (
        <details className="space-y-2" open={unreadable}>
          <summary className="text-label font-medium text-ink-300 cursor-pointer select-none">
            {t("Server & sender details")}{" "}
            <span className="text-ink-500 font-normal">
              {unreadable ? t("(required — enter every field)") : t("(optional — blank keeps the current values)")}
            </span>
          </summary>
          <fieldset className="space-y-2 mt-2">
            <legend className="sr-only">{t("SMTP server and sender")}</legend>
            <p className="text-micro text-ink-500 break-words">
              {unreadable ? t("Nothing is kept from the unreadable settings. Enter the server, port, username and sender address; the sender name is optional.") : t("Leave everything blank to keep the live server and sender. Only fill a field you intend to change.")}
            </p>
            <div>
              <label htmlFor={`${scopesId}-host`} className="text-label text-ink-300">{t("Server host")}</label>
              <input
                id={`${scopesId}-host`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.host}
                onChange={(e) => setSmtp((cur) => ({ ...cur, host: e.target.value }))}
                placeholder={row.smtp?.host ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={`${scopesId}-transport`} className="text-label text-ink-300">{t("Port & security")}</label>
              <select
                id={`${scopesId}-transport`}
                value={smtpTransport}
                onChange={(e) => setSmtpTransport(e.target.value)}
                className="field w-full mt-1"
                disabled={busy}
              >
                {row.smtp ? (
                  <option value="">{t("Keep current — {port} ({mode})").replace("{port}", String(row.smtp.port ?? "")).replace("{mode}", () => row.smtp!.tls_mode === "implicit" ? t("implicit TLS") : t("STARTTLS"))}</option>
                ) : (
                  <option value="">{t("Choose…")}</option>
                )}
                <option value="implicit">{t("465 — implicit TLS")}</option>
                <option value="starttls">{t("587 — STARTTLS")}</option>
              </select>
            </div>
            <div>
              <label htmlFor={`${scopesId}-username`} className="text-label text-ink-300">{t("Username")}</label>
              <input
                id={`${scopesId}-username`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.username}
                onChange={(e) => setSmtp((cur) => ({ ...cur, username: e.target.value }))}
                placeholder={row.smtp?.username ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={`${scopesId}-sender`} className="text-label text-ink-300">{t("Sender address (verified)")}</label>
              <input
                id={`${scopesId}-sender`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.sender}
                onChange={(e) => setSmtp((cur) => ({ ...cur, sender: e.target.value }))}
                placeholder={row.smtp?.sender ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={`${scopesId}-sender_name`} className="text-label text-ink-300">{t("Sender name")}</label>
              <input
                id={`${scopesId}-sender_name`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.sender_name}
                onChange={(e) => setSmtp((cur) => ({ ...cur, sender_name: e.target.value }))}
                placeholder={row.smtp?.sender_name ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
          </fieldset>
        </details>
      )}
      {/* Scopes only exist for token providers — SMTP rotation preserves
         the live scopes and never exposes a raw scopes box. */}
      {!isSmtp && (
        <div>
          <label htmlFor={scopesId} className="text-label font-medium text-ink-200">
            {t("Scopes")} <span className="text-ink-500 font-normal">{t("(optional — blank keeps the current scopes)")}</span>
          </label>
          <input
            id={scopesId}
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={scopes}
            onChange={(e) => setScopes(e.target.value)}
            placeholder={row.scopes.join(", ")}
            className="field w-full mt-1"
            disabled={busy}
          />
        </div>
      )}
      {error && (
        <p className="text-label text-fail break-words" role="alert">
          {t(error)}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button variant="primary" size="sm" type="submit" loading={busy} disabled={token.trim() === ""}>
          {busy ? t("Replacing…") : t("Replace credential")}
        </Button>
        <Button variant="ghost" size="sm" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
      </div>
    </form>
  );
}

/** Revoke with an explicit confirmation — nothing happens on the first click. */
export function RevokeConfirm({
  row,
  onDone,
  onClose,
  hostedPlatform = false,
  hostedSmtp = false,
  inDrawer = false,
}: {
  row: Connection;
  onDone: () => void;
  onClose: () => void;
  /** A hosted platform account: revoke disables the provider account and
   *  removes its selected property, not a local SMTP binding. */
  hostedPlatform?: boolean;
  /** The hosted SMTP store refuses disconnect while there is a live app binding. */
  hostedSmtp?: boolean;
  inDrawer?: boolean;
}) {
  const t = useTranslate();
  const [armed, setArmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // CAD-1319 review: a revoke is bound to the exact mounted row context —
  // id + credential revision + registration digest. A row swap (route or
  // refresh), a close, a rotation or an unmount invalidates the request,
  // so a late success can never navigate away from a newer view and a
  // late failure never reports on a different account.
  const revokeGen = useRef(0);
  const ctx = `${row.id}:${row.revision ?? "x"}:${row.registration_digest ?? "x"}`;
  const ctxRef = useRef(ctx);
  ctxRef.current = ctx;
  // Commit-phase cleanup (see AddConnection): an unmount driven by a
  // synchronous store change invalidates the in-flight revoke before the
  // next view commits, so a late success never navigates away.
  useLayoutEffect(() => {
    return () => {
      revokeGen.current += 1; // unmount/close invalidates any in-flight revoke
    };
  }, []);

  const submit = () => {
    if (busy || !armed) return;
    setBusy(true);
    setError(null);
    const gen = ++revokeGen.current;
    const want = ctxRef.current;
    api
      .connectionRevoke(row.id)
      .then(() => {
        if (gen !== revokeGen.current || ctxRef.current !== want) return;
        onDone();
      })
      .catch((e: ApiError) => {
        if (gen !== revokeGen.current || ctxRef.current !== want) return;
        setError(e.message ?? String(e));
      })
      .finally(() => {
        if (gen === revokeGen.current) setBusy(false);
      });
  };

  return (
    <div
      className={inDrawer ? "conn-revoke-panel" : "mt-3 space-y-2 border-t border-ink-700 pt-3"}
      aria-label={t("disconnect {connectionLabel}").replace("{connectionLabel}", () => String(connectionLabel(row) ?? ""))}
    >
      <p className="text-label text-ink-200 break-words">
        {hostedPlatform
          ? row.provider === "google_search_console"
            ? t("Disconnecting disables this provider account and revokes its connection grants. The default Search Console property is removed. This cannot be undone — connecting the account again creates a new connection.")
            : isAssetPinningProvider(row.provider)
              ? t("Disconnecting disables this provider account and revokes its connection grants. Any pinned ad account is removed. This cannot be undone — connecting the account again creates a new connection.")
              : t("Disconnecting disables this provider account and revokes its connection grants. This cannot be undone — connecting the account again creates a new connection.")
          : hostedSmtp
            ? t("Disconnecting removes this sending account. This cannot be undone.")
            : t("Disconnecting removes this connection's grants and its bindings and defaults, and closes its pending effects. This cannot be undone — re-enrolling the same account creates a new connection.")}
      </p>
      <label className="flex items-start gap-2 text-label text-ink-300">
        <input
          type="checkbox"
          checked={armed}
          onChange={(e) => setArmed(e.target.checked)}
          disabled={busy}
          className="mt-0.5"
        />
        <span>
          {hostedPlatform
            ? row.provider === "google_search_console"
              ? t("I understand disconnecting {connectionLabel} disables the provider account and removes its default property.").replace("{connectionLabel}", () => connectionLabel(row))
              : isAssetPinningProvider(row.provider)
                ? t("I understand disconnecting {connectionLabel} disables the provider account and removes its pinned account.").replace("{connectionLabel}", () => connectionLabel(row))
                : t("I understand disconnecting {connectionLabel} disables the provider account and revokes its connection grants.").replace("{connectionLabel}", () => connectionLabel(row))
            : hostedSmtp
              ? t("I understand this sending account will be removed.")
              : t("I understand disconnecting {connectionLabel} removes its grants and bindings and closes pending effects.").replace("{connectionLabel}", () => connectionLabel(row))}
        </span>
      </label>
      {error && (
        <p className="text-label text-fail break-words" role="alert">
          {t(error)}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button variant="danger" size="sm" onClick={submit} loading={busy} disabled={!armed}>
          {busy
            ? t("Disconnecting…")
            : hostedPlatform
              ? t("Disconnect account")
              : t("Disconnect")}
        </Button>
        <Button variant="ghost" size="sm" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
      </div>
    </div>
  );
}
