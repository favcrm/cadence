import { useEffect, useId, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslate } from "../../lib/locale";
import type { CustomMcpAuthKind, CustomMcpConnectionSummary } from "../../lib/types";
import { submitCustomMcpConnect } from "../settings/customMcpConnect";
import { customMcpAuthOptionLabel, validateCustomMcpUrlInput } from "../settings/customMcpView";

// Browser storage only locates the original attempt. It never establishes a grant.
export type SetupAttempt = { id: string; endpoint: string; nonce: string; profile?: string };
export type StandingOffer = { profile: string; endpoint_url: string; required_scopes: string[]; tool_name: string };

export function resumeStandingRead(id: string, tool: string): string {
  return `Custom MCP connection ${id} is ready. If my request in this chat is waiting for a read, finish only that read using ${tool}. If I only asked to connect, confirm that it is connected without running any tools.`;
}

export function parseSetupAttempt(value: string | null, endpoint: string): SetupAttempt | null {
  try {
    const [id, savedEndpoint = endpoint, nonce = "", profile] = (value ?? "").split("\n");
    return id ? { id, endpoint: new URL(savedEndpoint).href, nonce, ...(profile ? { profile } : {}) } : null;
  } catch {
    return null;
  }
}

export function sameSetupAttempt(a: SetupAttempt | null, b: SetupAttempt | null): boolean {
  return a !== null && b !== null && a.id === b.id && a.endpoint === b.endpoint && a.nonce === b.nonce && a.profile === b.profile;
}

export function readSetupAttempt(key: string, endpoint: string): SetupAttempt | null {
  for (const source of ["localStorage", "sessionStorage"] as const) {
    try {
      const attempt = parseSetupAttempt(window[source].getItem(key), endpoint);
      if (attempt) return attempt;
    } catch {
      // The other storage type may still be available.
    }
  }
  return null;
}

export async function setupMessageId(conversation: string, seq: number, attempt: SetupAttempt): Promise<string> {
  const bytes = new TextEncoder().encode(JSON.stringify([conversation, seq, attempt.id, attempt.endpoint, attempt.nonce]));
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return `mcp-setup-${Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

export function matchesSetupScopes(actual: readonly string[], expected: string | undefined): boolean {
  if (expected === undefined) return true;
  const scopes = expected.split(" ");
  return actual.length === scopes.length && scopes.every((scope) => actual.includes(scope));
}

export function CustomMcpSetupConfirmModal({
  setup,
  endpoint,
  returnTo,
  editEndpoint,
  canShareWorkspace,
  onClose,
  onOAuthStarted,
  onConnected,
}: {
  setup: { label: string; endpointUrl: string; requiredScopes?: string[]; returnTo: string };
  endpoint: string;
  returnTo: string;
  editEndpoint: boolean;
  canShareWorkspace: boolean;
  onClose: () => void;
  onOAuthStarted: (connectionId: string, endpointUrl: string, nonce: string) => void;
  onConnected: (connection: CustomMcpConnectionSummary) => void;
}) {
  const t = useTranslate();
  const baseId = useId();
  const [endpointUrl, setEndpointUrl] = useState(endpoint);
  const [editingUrl, setEditingUrl] = useState(editEndpoint);
  const [visibility, setVisibility] = useState<"personal" | "shared">("personal");
  const [authKind, setAuthKind] = useState<CustomMcpAuthKind>("auto");
  const [bearerToken, setBearerToken] = useState("");
  const [customHeadersText, setCustomHeadersText] = useState("");
  const [oauthClientId, setOauthClientId] = useState("");
  const [oauthClientSecret, setOauthClientSecret] = useState("");
  const [oauthScopesText, setOauthScopesText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [crossSite, setCrossSite] = useState<{ authorizationUrl: string; host: string } | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const urlError = validateCustomMcpUrlInput(endpointUrl);

  const submit = async () => {
    if (busy) return;
    setError(null);
    setBusy(true);
    try {
      const res = await submitCustomMcpConnect({
        name: setup.label,
        endpointUrl,
        urlError,
        visibility,
        authKind,
        bearerToken,
        customHeadersText,
        oauthClientId,
        oauthClientSecret,
        oauthScopesText,
        requiredScopesPreset: setup.requiredScopes,
        returnToBase: returnTo,
        requireOAuthRedirect:
          authKind === "auto" || authKind === "oauth" || authKind === "oauth_static",
      });
      if (!res.ok) {
        setError(t(res.error));
        return;
      }
      if (res.kind === "oauth_redirect") {
        onOAuthStarted(res.connectionId, res.normalizedEndpoint, res.nonce);
        if (res.sameSite) {
          if (typeof window !== "undefined") window.location.assign(res.authorizationUrl);
          return;
        }
        setCrossSite({
          authorizationUrl: res.authorizationUrl,
          host: res.discovery?.authorization_host ?? new URL(res.authorizationUrl).host,
        });
        return;
      }
      onConnected(res.connection);
    } finally {
      // Secrets exist only inside this single request; clear unconditionally.
      setBearerToken("");
      setCustomHeadersText("");
      setOauthClientSecret("");
      setBusy(false);
    }
  };

  const modal = (
    <div
      className="fixed inset-0 z-[80] flex items-center justify-center bg-black/50 p-4"
      role="presentation"
      onClick={() => {
        if (!busy) onClose();
      }}
    >
      <div
        className="card p-5 max-w-md w-full max-h-[calc(100dvh-2rem)] overflow-y-auto space-y-3 border border-ink-700 shadow-xl min-w-0"
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${baseId}-title`}
        data-mcp-confirm-modal
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-2">
          <div className="min-w-0">
            <h2 id={`${baseId}-title`} className="text-heading font-semibold text-ink-100 break-words">
              {t("Connect {label}").replace("{label}", () => setup.label)}
            </h2>
            <p className="text-micro text-ink-400 mt-0.5 break-words">
              {t("Read-only tools run automatically. Write actions will ask for your approval.")}
            </p>
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-sm shrink-0"
            disabled={busy}
            aria-label={t("Close")}
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        {crossSite ? (
          <div className="space-y-3" data-mcp-cross-site-confirm>
            <div className="rounded border border-accent/40 bg-accent/10 p-3 space-y-1.5 text-micro text-ink-300">
              <p className="text-label font-medium text-ink-100">{t("Confirm external sign-in host")}</p>
              <p className="break-words">
                {t("This server redirects OAuth sign-in to")} <code className="num text-ink-100">{crossSite.host}</code>.
              </p>
            </div>
            <div className="flex flex-wrap justify-end gap-2">
              <button type="button" className="btn btn-ghost btn-sm" onClick={() => setCrossSite(null)}>
                {t("Back")}
              </button>
              <a href={crossSite.authorizationUrl} className="btn btn-primary btn-sm">
                {t("Continue to OAuth sign-in →")}
              </a>
            </div>
          </div>
        ) : (
          <form noValidate
            className="space-y-3 min-w-0"
            onSubmit={(e) => {
              e.preventDefault();
              void submit();
            }}
          >
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <label htmlFor={`${baseId}-url`} className="text-label font-medium text-ink-200">
                  {t("Endpoint")}
                </label>
                <button
                  type="button"
                  className="lnk text-micro"
                  disabled={busy}
                  onClick={() => setEditingUrl((v) => !v)}
                >
                  {editingUrl ? t("Lock") : t("Edit endpoint")}
                </button>
              </div>
              <input
                id={`${baseId}-url`}
                type="url"
                required
                autoComplete="off"
                spellCheck={false}
                value={endpointUrl}
                onChange={(e) => setEndpointUrl(e.target.value)}
                readOnly={!editingUrl}
                disabled={busy}
                className="field w-full num text-micro"
              />
            </div>

            {setup.requiredScopes && setup.requiredScopes.length > 0 && (
              <p className="text-micro text-ink-300 break-words">
                {t("Required OAuth scopes")}: <code>{setup.requiredScopes.join(" ")}</code>
              </p>
            )}

            <div className="space-y-1">
              <span className="text-label font-medium text-ink-200">{t("Who can use this server")}</span>
              {canShareWorkspace ? (
                <div className="flex flex-wrap gap-2 pt-0.5" role="radiogroup" aria-label={t("Who can use this server")}>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={visibility === "personal"}
                    disabled={busy}
                    className={`btn btn-sm ${visibility === "personal" ? "btn-primary" : "btn-ghost"}`}
                    onClick={() => setVisibility("personal")}
                  >
                    {t("Personal (just me)")}
                  </button>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={visibility === "shared"}
                    disabled={busy}
                    className={`btn btn-sm ${visibility === "shared" ? "btn-primary" : "btn-ghost"}`}
                    onClick={() => setVisibility("shared")}
                  >
                    {t("Shared with company")}
                  </button>
                </div>
              ) : (
                <p className="text-micro text-ink-400 break-words">
                  {t("Personal (just me) — only your own assistant turns can use this server.")}
                </p>
              )}
            </div>

            <details className="text-micro text-ink-300" open={authKind !== "auto"}>
              <summary className="cursor-pointer select-none font-medium text-ink-300">
                {t("Advanced auth")}: <span className="text-ink-200">{t(customMcpAuthOptionLabel(authKind))}</span>
              </summary>
              <div className="mt-2 space-y-2">
                <div className="flex flex-wrap gap-1.5">
                  {(["auto", "oauth", "oauth_static", "bearer", "header"] as const).map((kind) => (
                    <button
                      key={kind}
                      type="button"
                      disabled={busy}
                      className={`btn btn-sm ${authKind === kind ? "btn-primary" : "btn-ghost"}`}
                      onClick={() => setAuthKind(kind)}
                    >
                      {t(customMcpAuthOptionLabel(kind))}
                    </button>
                  ))}
                </div>
                {authKind === "bearer" && (
                  <input
                    type="password"
                    autoComplete="off"
                    value={bearerToken}
                    onChange={(e) => setBearerToken(e.target.value)}
                    placeholder={t("Bearer token")}
                    className="field w-full num"
                    disabled={busy}
                  />
                )}
                {authKind === "header" && (
                  <textarea
                    rows={2}
                    value={customHeadersText}
                    onChange={(e) => setCustomHeadersText(e.target.value)}
                    placeholder="x-api-key: value"
                    className="field w-full num"
                    disabled={busy}
                  />
                )}
                {authKind === "oauth_static" && (
                  <div className="space-y-1.5">
                    <input
                      type="text"
                      autoComplete="off"
                      value={oauthClientId}
                      onChange={(e) => setOauthClientId(e.target.value)}
                      placeholder={t("OAuth client ID")}
                      className="field w-full num"
                      disabled={busy}
                    />
                    <input
                      type="password"
                      autoComplete="off"
                      value={oauthClientSecret}
                      onChange={(e) => setOauthClientSecret(e.target.value)}
                      placeholder={t("OAuth client secret (optional)")}
                      className="field w-full num"
                      disabled={busy}
                    />
                    <input
                      type="text"
                      autoComplete="off"
                      value={oauthScopesText}
                      onChange={(e) => setOauthScopesText(e.target.value)}
                      placeholder={t("Scopes (space-separated, optional)")}
                      className="field w-full num"
                      disabled={busy}
                    />
                  </div>
                )}
              </div>
            </details>

            {error && (
              <p className="text-micro text-fail break-words" role="alert">
                {error}
              </p>
            )}

            <div className="flex flex-wrap justify-end gap-2 pt-1">
              <button type="button" className="btn btn-ghost btn-sm" disabled={busy} onClick={onClose}>
                {t("Cancel")}
              </button>
              <button type="submit" className="btn btn-primary btn-sm" disabled={busy || urlError !== null}>
                {busy ? t("Connecting…") : t("Confirm & Connect")}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(modal, document.body) : modal;
}
