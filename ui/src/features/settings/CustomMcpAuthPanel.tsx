import type { Dispatch, ReactNode, SetStateAction } from "react";
import { useTranslate } from "../../lib/locale";
import type { CustomMcpConnectionSummary } from "../../lib/types";
import Button from "../../ui/Button";
import { customMcpAuthLabel } from "./customMcpView";
import {
  applyPermissionPreset,
  computePermissionSelectionDiff,
  groupOAuthScopes,
  humanizeOAuthScope,
  setModulePermissionLevel,
  type OAuthModuleLevel,
} from "./oauthPermissions";
import { MetaRow } from "./customMcpDrawerPrimitives";

export function CustomMcpAuthPanel({
  connection,
  canEdit,
  isOAuth,
  isStandingCatalog,
  busyAction,
  okBanner,
  disconnectControl,
  selectedScopes,
  setSelectedScopes,
  rotateKind,
  setRotateKind,
  rotateToken,
  setRotateToken,
  rotateHeadersText,
  setRotateHeadersText,
  onUpdatePermissionsOAuth,
  onReconnectOAuth,
  onSubmitRotate,
}: {
  connection: CustomMcpConnectionSummary;
  canEdit: boolean;
  isOAuth: boolean;
  isStandingCatalog: boolean;
  busyAction: string | null;
  okBanner: ReactNode;
  disconnectControl: ReactNode;
  selectedScopes: string[];
  setSelectedScopes: Dispatch<SetStateAction<string[]>>;
  rotateKind: "bearer" | "header" | "none";
  setRotateKind: (kind: "bearer" | "header" | "none") => void;
  rotateToken: string;
  setRotateToken: (value: string) => void;
  rotateHeadersText: string;
  setRotateHeadersText: (value: string) => void;
  onUpdatePermissionsOAuth: () => void;
  onReconnectOAuth: () => void;
  onSubmitRotate: () => void;
}) {
  const t = useTranslate();
  const permissionGroups = groupOAuthScopes(
    connection.oauth_supported_scopes ?? [],
    connection.oauth_scopes,
  );
  const selectedScopeSet = new Set(selectedScopes);
  const permissionDiff = computePermissionSelectionDiff(connection.oauth_scopes, selectedScopes);

  return (
    <div className="space-y-4 min-w-0">
      {okBanner}
      <div className="space-y-1.5">
        <span className="slabel">{t("Authentication")}</span>
        <dl className="text-label space-y-1">
          <MetaRow label={t("Mode")} value={t(customMcpAuthLabel(connection.auth_kind))} mono={false} />
          {connection.auth_hint && <MetaRow label={t("Credential / headers")} value={connection.auth_hint} />}
          {connection.oauth_issuer && <MetaRow label={t("OAuth issuer")} value={connection.oauth_issuer} />}
          {connection.oauth_scopes.length > 0 && <MetaRow label={t("Scopes")} value={connection.oauth_scopes.join(" ")} />}
        </dl>
      </div>
      {canEdit && isOAuth && !isStandingCatalog && permissionGroups.length > 0 && (
        <div className="border-t border-ink-700 pt-3 space-y-3" data-mcp-permission-matrix>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <span className="slabel">{t("Provider permissions")}</span>
              <p className="text-micro text-ink-400">
                {t("Grant or restrict access per module. Changes take effect after one OAuth approval.")}
              </p>
            </div>
            <div className="flex flex-wrap gap-1.5">
              <Button
                size="sm"
                variant="ghost"
                disabled={busyAction !== null}
                onClick={() => setSelectedScopes(applyPermissionPreset(permissionGroups, "read_all", connection.oauth_scopes))}
              >
                {t("Read-only all")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busyAction !== null}
                onClick={() => setSelectedScopes(applyPermissionPreset(permissionGroups, "read_write_all", connection.oauth_scopes))}
              >
                {t("Read + Write all")}
              </Button>
            </div>
          </div>
          <div className="rounded border border-ink-700 divide-y divide-ink-800 bg-ink-900/40">
            {permissionGroups.map((group) => {
              const hasWrite = group.writeScopes.some((s) => selectedScopeSet.has(s));
              const hasRead =
                group.readScopes.some((s) => selectedScopeSet.has(s)) ||
                group.otherScopes.some((s) => selectedScopeSet.has(s));
              const currentLevel: OAuthModuleLevel = hasWrite ? "write" : hasRead ? "read" : "off";
              const canRead = group.readScopes.length > 0 || group.otherScopes.length > 0;
              const canWrite = group.writeScopes.length > 0;
              const options: Array<{ level: OAuthModuleLevel; label: string }> = [
                { level: "off", label: t("Off") },
                ...(canRead ? [{ level: "read" as const, label: t("Read") }] : []),
                ...(canWrite ? [{ level: "write" as const, label: t("Read + Write") }] : []),
              ];
              return (
                <div
                  key={group.moduleKey}
                  className="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
                  data-permission-module={group.moduleKey}
                >
                  <div className="min-w-0">
                    <span className="text-label font-medium text-ink-200">{t(group.moduleLabel)}</span>
                    <span className="block text-micro text-ink-500 num">{group.allScopes.join(", ")}</span>
                  </div>
                  <div className="flex items-center gap-1" role="radiogroup" aria-label={group.moduleLabel}>
                    {options.map((opt) => {
                      const active = currentLevel === opt.level;
                      return (
                        <button
                          key={opt.level}
                          type="button"
                          role="radio"
                          aria-checked={active}
                          disabled={busyAction !== null}
                          onClick={() =>
                            setSelectedScopes((prev) =>
                              setModulePermissionLevel(permissionGroups, prev, group.moduleKey, opt.level),
                            )
                          }
                          className={`btn btn-sm ${active ? "btn-primary" : "btn-ghost"}`}
                        >
                          {opt.label}
                        </button>
                      );
                    })}
                  </div>
                </div>
              );
            })}
          </div>
          {permissionDiff.dirty && (
            <div className="rounded border border-ink-700 bg-ink-850 px-3 py-2 text-micro space-y-1" data-mcp-permission-diff>
              <div className="font-medium text-ink-200">
                {t("Pending permission changes")} (
                {permissionDiff.added.length > 0 ? `+${permissionDiff.added.length}` : "0"} /{" "}
                {permissionDiff.removed.length > 0 ? `-${permissionDiff.removed.length}` : "0"})
              </div>
              {permissionDiff.added.length > 0 && (
                <p className="text-ink-300 break-words">
                  + {permissionDiff.added.map((s) => humanizeOAuthScope(s).description).join(" · ")}
                </p>
              )}
              {permissionDiff.removed.length > 0 && (
                <p className="text-ink-400 break-words">
                  - {permissionDiff.removed.map((s) => humanizeOAuthScope(s).description).join(" · ")}
                </p>
              )}
            </div>
          )}
          <div className="flex flex-wrap items-center gap-2">
            <Button
              size="sm"
              variant="primary"
              loading={busyAction === "oauth-permissions"}
              disabled={busyAction !== null || !permissionDiff.dirty || selectedScopes.length === 0}
              onClick={onUpdatePermissionsOAuth}
            >
              {t("Update permissions")}
            </Button>
            {permissionDiff.dirty && (
              <Button
                size="sm"
                variant="ghost"
                disabled={busyAction !== null}
                onClick={() => setSelectedScopes(connection.oauth_scopes)}
              >
                {t("Reset")}
              </Button>
            )}
          </div>
        </div>
      )}
      {canEdit && (!isStandingCatalog || connection.status === "auth_expired") && (
        <div className="border-t border-ink-700 pt-3 space-y-2.5">
          {isOAuth ? (
            <div className="space-y-2">
              <p className="text-label text-ink-300 break-words">{t("Re-authorize with the remote MCP server via OAuth 2.1 + PKCE.")}</p>
              <Button size="sm" variant="primary" loading={busyAction === "oauth"} disabled={busyAction !== null} onClick={onReconnectOAuth}>
                {t("Reconnect via OAuth")}
              </Button>
            </div>
          ) : (
            <form noValidate className="space-y-2.5" onSubmit={(e) => { e.preventDefault(); onSubmitRotate(); }}>
              <span className="slabel">{t("Rotate credentials")}</span>
              <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label={t("Credential type")}>
                {(["bearer", "header", "none"] as const).map((kindOpt) => (
                  <button key={kindOpt} type="button" role="radio" aria-checked={rotateKind === kindOpt} disabled={busyAction !== null} className="conn-policy-opt flex-1" onClick={() => setRotateKind(kindOpt)}>
                    <b>{kindOpt === "bearer" ? t("Bearer token") : kindOpt === "header" ? t("Custom headers") : t("No auth")}</b>
                  </button>
                ))}
              </div>
              {rotateKind === "bearer" && (
                <input
                  type="password" autoComplete="off" spellCheck={false} value={rotateToken}
                  onChange={(e) => setRotateToken(e.target.value)} placeholder={t("New Bearer token")}
                  aria-label={t("New Bearer token")} className="field w-full num" disabled={busyAction !== null}
                />
              )}
              {rotateKind === "header" && (
                <textarea
                  rows={3} autoComplete="off" spellCheck={false} value={rotateHeadersText}
                  onChange={(e) => setRotateHeadersText(e.target.value)} placeholder={"X-API-Key: ..."}
                  aria-label={t("Replacement HTTP headers")} className="field w-full num" disabled={busyAction !== null}
                />
              )}
              <Button size="sm" variant="secondary" type="submit" loading={busyAction === "rotate"} disabled={busyAction !== null}>
                {busyAction === "rotate" ? t("Updating…") : t("Update credentials")}
              </Button>
            </form>
          )}
        </div>
      )}
      {!isStandingCatalog && disconnectControl}
    </div>
  );
}
