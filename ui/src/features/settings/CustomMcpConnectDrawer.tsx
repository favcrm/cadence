import { useId, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { normalizeUrlInput } from "../../lib/urlInput";
import type {
  CustomMcpAuthKind,
  CustomMcpConnectionSummary,
  CustomMcpOAuthDiscovery,
} from "../../lib/types";
import Button from "../../ui/Button";
import { customMcpAuthOptionLabel, validateCustomMcpUrlInput } from "./customMcpView";
import { submitCustomMcpConnect } from "./customMcpConnect";
import SettingsDrawer from "./SettingsDrawer";
import { MetaRow, PolicyRadio } from "./customMcpDrawerPrimitives";
import "./connections.css";

/**
 * Connect a new remote Streamable HTTP Custom MCP server.
 * Auto MCP OAuth 2.1 + PKCE (RFC 9728 / DCR) is the default; Manual Auth
 * (Bearer, Headers, Pre-registered OAuth client, No auth) sits in `<details>`.
 */
export function CustomMcpConnectDrawer({
  onClose,
  onConnected,
  onOAuthStarted,
  setup,
  canShareWorkspace = true,
  onRedirect,
}: {
  onClose: () => void;
  onConnected: (connection: CustomMcpConnectionSummary) => void;
  onOAuthStarted: (connectionId: string, endpointUrl: string, nonce: string) => void;
  setup?: { label: string; endpointUrl: string; requiredScopes?: string[]; returnTo: string; editEndpoint?: boolean };
  canShareWorkspace?: boolean;
  onRedirect?: (url: string) => void;
}) {
  const t = useTranslate();
  const baseId = useId();
  const [name, setName] = useState(setup?.label ?? "");
  const [endpointUrl, setEndpointUrl] = useState(setup?.endpointUrl ?? "");
  const [urlTouched, setUrlTouched] = useState(false);
  const [visibility, setVisibility] = useState<"shared" | "personal">("personal");
  const [authKind, setAuthKind] = useState<CustomMcpAuthKind>("auto");
  const [bearerToken, setBearerToken] = useState("");
  const [customHeadersText, setCustomHeadersText] = useState("");
  const [oauthClientId, setOauthClientId] = useState("");
  const [oauthClientSecret, setOauthClientSecret] = useState("");
  const [oauthScopesText, setOauthScopesText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [discoveryStep, setDiscoveryStep] = useState<{
    authorizationUrl: string;
    connectionId: string;
    discovery?: CustomMcpOAuthDiscovery;
  } | null>(null);

  let urlError = validateCustomMcpUrlInput(endpointUrl);
  if (!urlError && setup?.editEndpoint) {
    const edited = new URL(normalizeUrlInput(endpointUrl));
    if (edited.origin !== new URL(setup.endpointUrl).origin) {
      urlError = "Use the same server origin, or request a new setup card.";
    } else if (edited.search || edited.hash) {
      urlError = "Enter the server URL without a query or fragment.";
    }
  }

  const submit = async () => {
    if (busy) return;
    setUrlTouched(true);
    setError(null);
    setBusy(true);
    try {
      const res = await submitCustomMcpConnect({
        name,
        endpointUrl,
        urlError,
        visibility,
        authKind,
        bearerToken,
        customHeadersText,
        oauthClientId,
        oauthClientSecret,
        oauthScopesText,
        requiredScopesPreset: setup?.requiredScopes,
        returnToBase: setup?.returnTo,
        requireOAuthRedirect: Boolean(setup),
      });
      if (!res.ok) {
        setError(res.error);
        return;
      }
      if (res.kind === "oauth_redirect") {
        onOAuthStarted(res.connectionId, res.normalizedEndpoint, res.nonce);
        if (res.sameSite) {
          if (onRedirect) onRedirect(res.authorizationUrl);
          else if (typeof window !== "undefined") window.location.assign(res.authorizationUrl);
          return;
        }
        setDiscoveryStep({
          authorizationUrl: res.authorizationUrl,
          connectionId: res.connectionId,
          ...(res.discovery ? { discovery: res.discovery } : {}),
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

  const previewHost =
    discoveryStep?.discovery?.authorization_host ??
    (discoveryStep ? new URL(discoveryStep.authorizationUrl).host : "");

  return (
    <SettingsDrawer title={t("Connect custom MCP server")} onClose={onClose}>
      <div className="custmcp-steps" aria-label={t("Setup steps")}>
        <span className="custmcp-step" data-active={!discoveryStep ? "true" : undefined}>{t("1. Endpoint")}</span>
        <span className="custmcp-step" data-active={discoveryStep ? "true" : undefined}>{t("2. Discovery & Consent")}</span>
        <span className="custmcp-step">{t("3. Pinned Tools")}</span>
      </div>
      <p className="text-label text-ink-400 break-words">
        {t("Connect a remote Streamable HTTP (https://) MCP server. Auto OAuth 2.1 + PKCE discovers metadata automatically; read-only tools run immediately and write actions ask for approval first.")}
      </p>
      {discoveryStep ? (
        <div className="rounded border border-accent/40 bg-accent/10 p-3 space-y-2.5" role="status" data-mcp-discovery-preview>
          <p className="text-label font-medium text-ink-100">{t("OAuth discovery verified")}</p>
          <dl className="text-micro space-y-1 text-ink-300">
            <MetaRow label={t("Authorization host")} value={previewHost} />
            {discoveryStep.discovery?.issuer && <MetaRow label={t("OAuth issuer")} value={discoveryStep.discovery.issuer} />}
            <MetaRow label={t("Client registration")} mono={false} value={discoveryStep.discovery?.registration === "static" ? t("Static pre-registered OAuth client") : t("Dynamic Client Registration (RFC 7591)")} />
            {discoveryStep.discovery?.resource_metadata_url && <MetaRow label={t("Resource metadata")} value={discoveryStep.discovery.resource_metadata_url} />}
            {discoveryStep.discovery && discoveryStep.discovery.scopes.length > 0 && <MetaRow label={t("Scopes")} value={discoveryStep.discovery.scopes.join(" ")} />}
          </dl>
          <p className="text-micro text-ink-300 break-words">
            {setup
              ? t("Approve access at the provider. You will return to this conversation to verify the connection.")
              : t("Approve access at the provider. You will return to Settings → Connections to review pinned tools.")}
          </p>
          <div className="flex flex-wrap gap-2">
            <a href={discoveryStep.authorizationUrl} className="btn btn-primary btn-sm">{t("Continue to OAuth sign-in →")}</a>
            <Button size="sm" variant="ghost" onClick={() => setDiscoveryStep(null)}>{t("Back")}</Button>
            <Button size="sm" variant="ghost" onClick={onClose}>{t("Close")}</Button>
          </div>
        </div>
      ) : (
        <form noValidate className="space-y-3 min-w-0" onSubmit={(e) => { e.preventDefault(); void submit(); }}>
          <div>
            <label htmlFor={`${baseId}-name`} className="text-label font-medium text-ink-200">{t("Server name")}</label>
            <input id={`${baseId}-name`} type="text" maxLength={80} required autoComplete="off" value={name} onChange={(e) => setName(e.target.value)} placeholder="Acme Billing MCP" className="field w-full mt-1" disabled={busy} readOnly={!!setup} />
          </div>
          <div>
            <label htmlFor={`${baseId}-url`} className="text-label font-medium text-ink-200">{t("MCP endpoint URL")}</label>
            <input
              id={`${baseId}-url`} type="url" required autoComplete="off" spellCheck={false} value={endpointUrl}
              onChange={(e) => { setEndpointUrl(e.target.value); if (!urlTouched) setUrlTouched(true); }}
              placeholder="https://mcp.example.com/v1/mcp" className="field w-full mt-1 num" disabled={busy} readOnly={!!setup && !setup.editEndpoint}
            />
            {urlTouched && endpointUrl.trim() !== "" && urlError !== null && (
              <p className="text-micro text-fail mt-1 break-words" role="alert">{t(urlError)}</p>
            )}
          </div>
          {setup?.requiredScopes && (
            <p className="text-label text-ink-300 break-words">
              {t("Required OAuth scopes")}: <code>{setup.requiredScopes.join(" ")}</code>
            </p>
          )}
          <div className="conn-policy-group">
            <span className="slabel">{t("Who can use this server")}</span>
            <div className="conn-policy-grid" role="radiogroup" aria-label={t("Who can use this server")}>
              <PolicyRadio checked={visibility === "personal"} disabled={busy} title={t("Just me (Personal)")} sub={t("Only your own assistant turns can use this server.")} onClick={() => setVisibility("personal")} />
              {canShareWorkspace && (
                <PolicyRadio checked={visibility === "shared"} disabled={busy} title={t("Shared with company")} sub={t("All workspace members and approved agents can use enabled tools.")} onClick={() => setVisibility("shared")} />
              )}
            </div>
          </div>
          <details className="custmcp-manual" open={authKind !== "auto"}>
            <summary className="text-label font-medium text-ink-300 cursor-pointer select-none">
              {t("Authentication mode")}: <span className="text-ink-200">{t(customMcpAuthOptionLabel(authKind))}</span>
            </summary>
            <div className="mt-2.5 space-y-2.5">
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-1.5" role="radiogroup" aria-label={t("Authentication mode")}>
                {(
                  [
                    { id: "auto", label: "Auto MCP OAuth 2.1", hint: "RFC 9728 discovery + DCR" },
                    { id: "bearer", label: "Bearer token", hint: "Static API key or PAT" },
                    { id: "header", label: "Custom headers", hint: "X-API-Key / Tenant headers" },
                    { id: "oauth_static", label: "OAuth client ID", hint: "Pre-registered client + PKCE" },
                    { id: "none", label: "No auth", hint: "Public read-only HTTPS server" },
                  ] as const
                ).filter((opt) => !setup || opt.id === "auto" || opt.id === "oauth_static").map((opt) => (
                  <button key={opt.id} type="button" role="radio" aria-checked={authKind === opt.id} disabled={busy} className="conn-policy-opt" onClick={() => setAuthKind(opt.id)}>
                    <b>{t(opt.label)}</b>
                    <small>{t(opt.hint)}</small>
                  </button>
                ))}
              </div>
              {authKind === "bearer" && (
                <div>
                  <label htmlFor={`${baseId}-bearer`} className="text-label text-ink-300">{t("Bearer token")}</label>
                  <input id={`${baseId}-bearer`} type="password" autoComplete="off" spellCheck={false} value={bearerToken} onChange={(e) => setBearerToken(e.target.value)} placeholder="sk_live_..." className="field w-full mt-1 num" disabled={busy} />
                </div>
              )}
              {authKind === "header" && (
                <div>
                  <label htmlFor={`${baseId}-headers`} className="text-label text-ink-300">{t("Custom HTTP headers (one Header: Value per line)")}</label>
                  <textarea id={`${baseId}-headers`} rows={3} autoComplete="off" spellCheck={false} value={customHeadersText} onChange={(e) => setCustomHeadersText(e.target.value)} placeholder={"X-API-Key: ...\nX-Tenant-Id: acme"} className="field w-full mt-1 num" disabled={busy} />
                </div>
              )}
              {authKind === "oauth_static" && (
                <div className="space-y-2">
                  <div>
                    <label htmlFor={`${baseId}-cid`} className="text-label text-ink-300">{t("OAuth Client ID")}</label>
                    <input id={`${baseId}-cid`} type="text" autoComplete="off" spellCheck={false} value={oauthClientId} onChange={(e) => setOauthClientId(e.target.value)} className="field w-full mt-1 num" disabled={busy} />
                  </div>
                  <div>
                    <label htmlFor={`${baseId}-csec`} className="text-label text-ink-300">{t("OAuth Client Secret (optional)")}</label>
                    <input id={`${baseId}-csec`} type="password" autoComplete="off" spellCheck={false} value={oauthClientSecret} onChange={(e) => setOauthClientSecret(e.target.value)} className="field w-full mt-1 num" disabled={busy} />
                  </div>
                  {!setup?.requiredScopes && (
                  <div>
                    <label htmlFor={`${baseId}-scopes`} className="text-label text-ink-300">{t("Scopes (optional, space-separated)")}</label>
                    <input id={`${baseId}-scopes`} type="text" autoComplete="off" spellCheck={false} value={oauthScopesText} onChange={(e) => setOauthScopesText(e.target.value)} placeholder="mcp:read mcp:write" className="field w-full mt-1 num" disabled={busy} />
                  </div>
                  )}
                </div>
              )}
              {(authKind === "bearer" || authKind === "header" || authKind === "oauth_static") && (
                <p className="text-micro text-ink-500 break-words">
                  {t("Credentials are encrypted at rest inside Cadence custody and cleared from this browser immediately after saving.")}
                </p>
              )}
            </div>
          </details>
          {error && <p className="text-label text-fail break-words" role="alert">{t(error)}</p>}
          <div className="conn-actions flex flex-wrap gap-2">
            <Button variant="primary" type="submit" loading={busy}>
              {busy ? t("Connecting…") : authKind === "auto" || authKind === "oauth" || authKind === "oauth_static" ? t("Connect via OAuth →") : t("Connect & discover tools")}
            </Button>
            <Button variant="ghost" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
          </div>
        </form>
      )}
    </SettingsDrawer>
  );
}
