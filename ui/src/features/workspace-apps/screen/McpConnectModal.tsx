import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../../../lib/api";
import { useTranslate } from "../../../lib/locale";
import type { CustomMcpConnectionSummary } from "../../../lib/types";
import Button from "../../../ui/Button";
import { IconCheck, IconLock } from "../../../ui/icons";
import { customMcpAuthorizationUrl, customMcpErrorText } from "../../settings/customMcpView";
import {
  computePreConsentScopes,
  humanizeOAuthScope,
  openOAuthPopup,
} from "../../settings/oauthPermissions";
import { WorkspaceDialog } from "../WorkspaceDialog";
import type { ActionResult } from "./screenProtocol";

export interface McpConnectModalRequest {
  appName: string;
  appTitle: string;
  endpointUrl?: string;
  name?: string;
  requiredScopes?: string[];
  section?: string;
  connectionId?: string;
  returnTo: string;
  resolve: (result: ActionResult) => void;
}

function sameEndpoint(a: string, b: string): boolean {
  try {
    const ua = new URL(a);
    const ub = new URL(b);
    return ua.origin === ub.origin && ua.pathname.replace(/\/+$/, "") === ub.pathname.replace(/\/+$/, "");
  } catch {
    return a.replace(/\/+$/, "") === b.replace(/\/+$/, "");
  }
}

export function McpConnectModal({
  request,
  onConnected,
  onDismiss,
}: {
  request: McpConnectModalRequest;
  onConnected: (connectionId: string | null) => void;
  onDismiss: () => void;
}) {
  const t = useTranslate();
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [existing, setExisting] = useState<CustomMcpConnectionSummary | null>(null);
  const [includeAllRead, setIncludeAllRead] = useState(true);
  const [includeWrite, setIncludeWrite] = useState(false);
  const [showGranted, setShowGranted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [statusNote, setStatusNote] = useState<string | null>(null);
  const popupCleanupRef = useRef<(() => void) | null>(null);
  const settledRef = useRef(false);

  const settle = (result: ActionResult) => {
    if (settledRef.current) return;
    settledRef.current = true;
    popupCleanupRef.current?.();
    popupCleanupRef.current = null;
    request.resolve(result);
    onDismiss();
  };

  useEffect(() => {
    return () => {
      popupCleanupRef.current?.();
      if (!settledRef.current) {
        settledRef.current = true;
        request.resolve({ ok: false, refusal: { code: "cancelled", text: "Authorization cancelled." } });
      }
    };
  }, [request]);

  const loadConnections = async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const res = await api.customMcpList(true);
      const match = res.connections.find((conn) => {
        if (conn.status === "revoked") return false;
        if (request.connectionId) return conn.id === request.connectionId;
        if (request.endpointUrl) return sameEndpoint(conn.endpoint_url, request.endpointUrl);
        return false;
      }) ?? null;
      setExisting(match);
    } catch (e: unknown) {
      setLoadError(customMcpErrorText(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void loadConnections();
  }, [request.connectionId, request.endpointUrl]);

  const existingScopes = useMemo(() => existing?.oauth_scopes ?? [], [existing]);
  const supportedScopes = useMemo(() => existing?.oauth_supported_scopes ?? [], [existing]);
  const requestedScopes = useMemo(() => request.requiredScopes ?? [], [request.requiredScopes]);

  const existingSet = useMemo(() => new Set(existingScopes), [existingScopes]);
  const newlyRequested = useMemo(
    () => requestedScopes.filter((s) => !existingSet.has(s)),
    [requestedScopes, existingSet],
  );

  const extraReadScopes = useMemo(
    () =>
      supportedScopes.filter(
        (s) =>
          !existingSet.has(s) &&
          !requestedScopes.includes(s) &&
          humanizeOAuthScope(s).verb === "read",
      ),
    [supportedScopes, existingSet, requestedScopes],
  );

  const writeScopesAvailable = useMemo(
    () =>
      supportedScopes.some(
        (s) => !existingSet.has(s) && humanizeOAuthScope(s).verb === "write",
      ),
    [supportedScopes, existingSet],
  );

  const candidateScopes = useMemo(
    () =>
      computePreConsentScopes({
        existingScopes,
        requestedScopes,
        supportedScopes,
        includeAllRead: extraReadScopes.length > 0 && includeAllRead,
        includeWrite,
      }),
    [existingScopes, requestedScopes, supportedScopes, extraReadScopes.length, includeAllRead, includeWrite],
  );

  const candidateAdded = useMemo(
    () => candidateScopes.filter((s) => !existingSet.has(s)),
    [candidateScopes, existingSet],
  );

  const providerLabel =
    existing?.name ||
    request.name ||
    (request.endpointUrl ? new URL(request.endpointUrl).hostname : t("External provider"));

  const startAuthorize = async () => {
    if (busy || loading) return;
    setBusy(true);
    setStatusNote(null);
    try {
      const scopesPayload =
        candidateScopes.length > 0
          ? candidateScopes
          : requestedScopes.length > 0
            ? requestedScopes
            : undefined;
      let authUrl: string | null = null;
      let targetConnId: string | null = existing?.id ?? null;

      if (existing) {
        const reply = await api.customMcpOAuthStart(existing.id, {
          return_to: request.returnTo,
          ...(scopesPayload ? { required_scopes: scopesPayload } : {}),
          scope_mode: "union",
          popup: true,
        });
        authUrl = customMcpAuthorizationUrl(reply);
        targetConnId = reply.connection_id;
      } else if (request.endpointUrl) {
        const reply = await api.customMcpCreate({
          name: request.name || new URL(request.endpointUrl).hostname,
          endpoint_url: request.endpointUrl,
          auth_kind: "oauth",
          visibility: "shared",
          ...(scopesPayload ? { required_scopes: scopesPayload } : {}),
          return_to: request.returnTo,
          popup: true,
        });
        if (reply.mode === "connected") {
          settledRef.current = true;
          onConnected(reply.connection.id);
          request.resolve({
            ok: true,
            data: { started: false, connected: true, connection_id: reply.connection.id },
          });
          onDismiss();
          return;
        }
        authUrl = customMcpAuthorizationUrl(reply);
        targetConnId = reply.connection_id;
      }

      if (!authUrl) {
        setStatusNote(t("Server did not return a valid https:// authorization URL."));
        setBusy(false);
        return;
      }

      let blocked = false;
      popupCleanupRef.current = openOAuthPopup(authUrl, {
        expectedOrigin: window.location.origin,
        onBlocked: () => {
          blocked = true;
          window.location.assign(authUrl!);
        },
        onComplete: (outcome) => {
          popupCleanupRef.current = null;
          if (outcome.outcome === "connected") {
            settledRef.current = true;
            onConnected(outcome.connectionId ?? targetConnId);
            request.resolve({
              ok: true,
              data: {
                started: false,
                connected: true,
                connection_id: outcome.connectionId ?? targetConnId,
              },
            });
            onDismiss();
            return;
          }
          setBusy(false);
          setStatusNote(
            outcome.outcome === "cancelled"
              ? t("Authorization cancelled. You can adjust permissions and try again.")
              : t("Authorization could not complete. Try again."),
          );
        },
        onClosedWithoutComplete: () => {
          popupCleanupRef.current = null;
          setBusy(false);
          setStatusNote(t("Authorization window closed before completing."));
        },
      });
      if (blocked) popupCleanupRef.current = null;
    } catch (e: unknown) {
      setBusy(false);
      setStatusNote(customMcpErrorText(e));
    }
  };

  return (
    <WorkspaceDialog
      title={t("Authorize {provider}").replace("{provider}", () => providerLabel)}
      subtitle={request.appTitle}
      badge={existing ? t("Step-up permissions") : t("Connect provider")}
      className="wa-confirm"
      onClose={() => settle({ ok: false, refusal: { code: "cancelled", text: "Authorization cancelled." } })}
      footer={
        <div className="flex flex-wrap items-center justify-end gap-2">
          <Button
            variant="ghost"
            disabled={busy}
            onClick={() =>
              settle({ ok: false, refusal: { code: "cancelled", text: "Authorization cancelled." } })
            }
          >
            {t("Cancel")}
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={loading || busy || Boolean(loadError)}
            onClick={() => void startAuthorize()}
          >
            {busy
              ? t("Waiting for approval…")
              : t("Continue to {provider}").replace("{provider}", () => providerLabel)}
          </Button>
        </div>
      }
    >
      <div className="space-y-3" data-mcp-preconsent-modal>
        {loading ? (
          <p className="text-label text-ink-400">{t("Checking existing provider permissions…")}</p>
        ) : loadError ? (
          <div className="space-y-2">
            <p className="text-label text-fail" role="alert">{loadError}</p>
            <Button size="sm" onClick={() => void loadConnections()}>{t("Retry")}</Button>
          </div>
        ) : (
          <>
            {existingScopes.length > 0 && (
              <div className="rounded border border-ink-700 bg-ink-900/40 px-3 py-2 space-y-1.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 text-label text-ink-200">
                    <IconCheck size={13} />
                    {t("Already granted")} ({existingScopes.length})
                  </span>
                  <button
                    type="button"
                    className="lnk text-micro"
                    onClick={() => setShowGranted((v) => !v)}
                  >
                    {showGranted ? t("Hide") : t("View")}
                  </button>
                </div>
                {showGranted && (
                  <p className="text-micro text-ink-400 break-words">
                    {existingScopes.map((s) => humanizeOAuthScope(s).description).join(" · ")}
                  </p>
                )}
              </div>
            )}

            <div className="space-y-1.5">
              <span className="slabel">
                {newlyRequested.length > 0
                  ? t("Requested by this screen")
                  : t("Provider connection")}
              </span>
              {newlyRequested.length > 0 ? (
                <ul className="space-y-1 text-label text-ink-100">
                  {newlyRequested.map((scope) => {
                    const info = humanizeOAuthScope(scope);
                    return (
                      <li key={scope} className="flex items-center justify-between gap-2 rounded border border-ink-700 bg-ink-850 px-2.5 py-1.5">
                        <span>{t(info.description)}</span>
                        <span className="chip bg-ink-800 text-ink-300 num">{info.moduleLabel}</span>
                      </li>
                    );
                  })}
                </ul>
              ) : (
                <p className="text-label text-ink-300">
                  {t("Re-connect your workspace session with {provider} to restore access.").replace("{provider}", () => providerLabel)}
                </p>
              )}
            </div>

            {extraReadScopes.length > 0 && (
              <label className="flex items-start gap-2 rounded border border-ink-700 bg-ink-900/40 px-3 py-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={includeAllRead}
                  disabled={busy}
                  onChange={(e) => setIncludeAllRead(e.target.checked)}
                />
                <span className="text-label text-ink-200 leading-snug">
                  {t("Also include read access for all other {provider} modules (+{count}) so your installed apps work without extra prompts.")
                    .replace("{provider}", () => providerLabel)
                    .replace("{count}", () => String(extraReadScopes.length))}
                </span>
              </label>
            )}

            {writeScopesAvailable && (
              <label className="flex items-start gap-2 rounded border border-ink-700 bg-ink-900/40 px-3 py-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={includeWrite}
                  disabled={busy}
                  onChange={(e) => setIncludeWrite(e.target.checked)}
                />
                <span className="text-label text-ink-300 leading-snug">
                  {t("Also include Draft & Write permissions (external sends still require workspace approval)")}
                </span>
              </label>
            )}

            <p className="text-micro text-ink-400 flex items-center gap-1.5">
              <IconLock size={12} />
              <span>
                {candidateAdded.length > 0
                  ? t("Opens a secure {provider} approval window (+{added} new, {total} total).")
                      .replace("{provider}", () => providerLabel)
                      .replace("{added}", () => String(candidateAdded.length))
                      .replace("{total}", () => String(candidateScopes.length))
                  : t("Opens a secure {provider} approval window.").replace("{provider}", () => providerLabel)}
              </span>
            </p>
          </>
        )}

        {statusNote && (
          <p className="text-label text-warn" role="status">
            {statusNote}
          </p>
        )}
      </div>
    </WorkspaceDialog>
  );
}
