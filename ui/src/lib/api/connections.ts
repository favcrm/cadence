import type { PrivateOperation } from "../privateSession";
import { del, get, post } from "./http";
import type {
  CalendarBoardSetup,
  ConnectionAssetPayload,
  ConnectionAssetsPayload,
  ConnectionPayload,
  ConnectionProvidersPayload,
  ConnectionSitePayload,
  ConnectionSitesPayload,
  ConnectionsPayload,
  ConnectionVerificationPayload,
  CustomMcpAuthKind,
  CustomMcpConnectionPayload,
  CustomMcpCreatePayload,
  CustomMcpGuideImportPayload,
  CustomMcpListPayload,
  CustomMcpOAuthScopeMode,
  CustomMcpOAuthStartPayload,
  CustomMcpRevokePayload,
  CustomMcpToolMode,
  TempChannelAuditDetailPayload,
  TempChannelAuditListPayload,
  TempChannelClosePayload,
  TempChannelDecidePayload,
  TempChannelDecision,
  TempChannelRotatePeerPayload,
} from "../types";

/**
 * `GET /api/connection-providers` — every registered provider with
 * its reviewed descriptor (CAD-688). Operator-only: the Settings
 * Connections page fetches it only when the board proves the
 * operator, so a viewer without the read never sees a 403.
 */
export const connectionProviders = () => get<ConnectionProvidersPayload>("/api/connection-providers");
/**
 * `POST /api/connection-providers/<provider>/connect` (CAD-1839) —
 * start a hosted provider's sign-in. The tenant worker owns the
 * credential and the OAuth state; this board sends an empty body and
 * receives only `{ok, hosted, url}`. Operator-only, same board
 * headers/credentials as every other connection write.
 */
export const connectionProviderConnect = (provider: string) =>
  post<{ ok: boolean; hosted: boolean; url?: string }>(
    `/api/connection-providers/${encodeURIComponent(provider)}/connect`,
    {},
  );
export const calendarSetup = (signal?: AbortSignal) =>
  get<CalendarBoardSetup>("/api/connections/google-calendar/setup", signal);
export const calendarConnect = (visibility: "personal" | "shared", replaceConnectionId?: string) =>
  post<unknown>("/api/connection-providers/googlecalendar/connect", {
    visibility,
    ...(replaceConnectionId !== undefined ? { replace_connection_id: replaceConnectionId } : {}),
  });
export const calendarAssets = (id: string) =>
  get<ConnectionAssetsPayload>(`/api/connections/${encodeURIComponent(id)}/assets?toolkit=googlecalendar`);
export const calendarPin = (id: string, value: string) =>
  post<ConnectionAssetPayload>(`/api/connections/${encodeURIComponent(id)}/asset?toolkit=googlecalendar`, { value });
export const calendarDisconnect = (id: string) =>
  post<{ connection_id: string; revoked: boolean }>(`/api/connections/${encodeURIComponent(id)}/revoke?toolkit=googlecalendar`, {});
/**
 * `GET /api/connection-custody/status` — the custody facts as the daemon
 * reports them: configured/unlocked/fenced, the isolation kind and whether
 * the deployment is protected. Never credential material, never a probe.
 */
export const connectionCustodyStatus = () =>
  get<{
    custody: {
      configured: boolean;
      unlocked: boolean;
      fenced: boolean;
      isolation: string;
      protected: boolean;
    };
  }>("/api/connection-custody/status");
/** `GET /api/connections` — every exact provider account (operator-only). */
export const connections = () => get<ConnectionsPayload>("/api/connections");
/** `GET /api/connections/<id>` — one connection's metadata (operator-only). */
export const connection = (id: string) =>
  get<ConnectionPayload>(`/api/connections/${encodeURIComponent(id)}`);
/**
 * `GET /api/connections/<id>/sites` — the live Search Console properties
 * and the current connection-level pin (operator-only). A provider
 * refusal is an error, never an empty list.
 */
export const connectionSites = (id: string) =>
  get<ConnectionSitesPayload>(`/api/connections/${encodeURIComponent(id)}/sites`);
/**
 * `POST /api/connections/<id>/site` — pin one verified Search Console
 * property (operator-only). The server re-reads the provider list before
 * storing the exact identifier.
 */
export const connectionSelectSite = (id: string, body: { site_url: string }) =>
  post<ConnectionSitePayload>(`/api/connections/${encodeURIComponent(id)}/site`, body);
/**
 * `DELETE /api/connections/<id>/site` — clear the default Search Console
 * property for this connection (operator-only).
 */
export const connectionClearSite = (id: string) =>
  del<{ site: null }>(`/api/connections/${encodeURIComponent(id)}/site`);
/**
 * `GET /api/connections/<id>/assets` — live provider assets (Search Console
 * properties, Meta ad accounts, Google Ads customers) and the current
 * connection-level pin (operator-only).
 */
export const connectionAssets = (id: string) =>
  get<ConnectionAssetsPayload>(`/api/connections/${encodeURIComponent(id)}/assets`);
/**
 * `POST /api/connections/<id>/asset` — pin one verified provider asset
 * (operator-only). The server re-reads live provider assets before storing.
 */
export const connectionSelectAsset = (id: string, body: { value: string }) =>
  post<ConnectionAssetPayload>(`/api/connections/${encodeURIComponent(id)}/asset`, body);
/**
 * `POST /api/connections` — enroll a scoped token for a supported
 * provider (CAD-688). Operator-only. The token crosses this one
 * request into daemon custody; the caller clears it immediately and
 * never stores it.
 */
export const connectionCreate = (body: {
  provider: string;
  account: string;
  shape: "token" | "smtp";
  token?: string;
  host?: string;
  port?: number;
  tls_mode?: string;
  username?: string;
  secret?: string;
  sender?: string;
  sender_name?: string;
  scopes: string[];
  accept_same_uid_risk?: boolean;
}) => post<ConnectionPayload>("/api/connections", body);
/**
 * `POST /api/connections/<id>/visibility` (CAD-2428) — share a hosted
 * platform account with the company or make it personal again. Owner
 * only; never revokes or clears a credential.
 */
export const connectionVisibility = (id: string, body: { visibility: "personal" | "shared" }) =>
  post<{ ok: boolean; visibility: string }>(
    `/api/connections/${encodeURIComponent(id)}/visibility`,
    body,
  );
/**
 * `POST /api/connections/<id>/rotate` — replace the credential,
 * preserving the connection's identity (operator-only). Omitting
 * `scopes` keeps the current scopes.
 */
export const connectionRotate = (
  id: string,
  body: {
    token?: string;
    secret?: string;
    host?: string;
    port?: number;
    tls_mode?: string;
    username?: string;
    sender?: string;
    sender_name?: string;
    scopes?: string[];
    accept_same_uid_risk?: boolean;
  },
) => post<ConnectionPayload>(`/api/connections/${encodeURIComponent(id)}/rotate`, body);
/** `POST /api/connections/<id>/revoke` — revoke it (operator-only). */
export const connectionRevoke = (id: string) =>
  post<{ connection_id: string; revoked: boolean }>(
    `/api/connections/${encodeURIComponent(id)}/revoke`,
    {},
  );
/** CAD-2556 / AOS-682: Custom MCP connectors on a hosted workspace. */
export const customMcpList = (details = true, operation?: PrivateOperation) =>
  get<CustomMcpListPayload>(details ? "/api/connections/mcp" : "/api/connections/mcp?details=false", undefined, operation);
export const customMcpCreate = (body: {
  name: string;
  endpoint_url: string;
  auth_kind?: CustomMcpAuthKind;
  visibility?: "shared" | "personal";
  bearer_token?: string;
  custom_headers?: Array<{ name: string; value: string }>;
  oauth_client?: { client_id: string; client_secret?: string; scopes?: string[] };
  required_scopes?: string[];
  standing_read_profile?: string;
  return_to?: string;
  popup?: boolean;
}) => post<CustomMcpCreatePayload>("/api/connections/mcp", body);
export const customMcpOAuthStart = (
  id: string,
  body?: {
    return_to?: string;
    required_scopes?: string[];
    scope_mode?: CustomMcpOAuthScopeMode;
    popup?: boolean;
  },
) =>
  post<CustomMcpOAuthStartPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/oauth/start`,
    body ?? {},
  );
export const customMcpSync = (id: string) =>
  post<CustomMcpConnectionPayload>(`/api/connections/mcp/${encodeURIComponent(id)}/sync`, {});
export const customMcpUpdateTools = (
  id: string,
  tools: Array<{ tool_name: string; mode: CustomMcpToolMode }>,
) =>
  post<CustomMcpConnectionPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/tools`,
    { tools },
  );
export const customMcpEnableReviewedRead = (
  id: string,
  toolName: string,
  readGuard: { snapshot_revision: number; tool_digest: string; tool_updated_at: number },
) =>
  post<CustomMcpConnectionPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/tools`,
    { tools: [{ tool_name: toolName, mode: "read" }], read_guard: readGuard },
  );
export const customMcpAllowCatalogReads = (id: string, snapshot_revision: number, operation?: PrivateOperation) =>
  post<CustomMcpConnectionPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/allow-catalog-reads`,
    { snapshot_revision },
    operation,
  );
export const customMcpAcceptDrift = (
  id: string,
  body?:
    | Array<{ tool_name: string; mode: CustomMcpToolMode }>
    | {
        tools?: Array<{ tool_name: string; mode: CustomMcpToolMode }>;
        tool_names?: string[];
      },
) =>
  post<CustomMcpConnectionPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/accept-drift`,
    Array.isArray(body) ? { tools: body } : (body ?? {}),
  );
export const customMcpRotateAuth = (
  id: string,
  body: {
    auth_kind: "bearer" | "header" | "none";
    bearer_token?: string;
    custom_headers?: Array<{ name: string; value: string }>;
  },
) =>
  post<CustomMcpConnectionPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/auth`,
    body,
  );
export const customMcpUpdateGuide = (
  id: string,
  body: { markdown: string; source?: string | null },
) =>
  post<CustomMcpConnectionPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/guide`,
    body,
  );
export const customMcpImportGuide = (id: string, url: string) =>
  post<CustomMcpGuideImportPayload>(
    `/api/connections/mcp/${encodeURIComponent(id)}/guide/import`,
    { url },
  );
export const customMcpRevoke = (id: string) =>
  del<CustomMcpRevokePayload>(`/api/connections/mcp/${encodeURIComponent(id)}`);
/** AOS-693 / CAD-2627: Temp channels Inspect & Audit on a hosted workspace. */
export const tempChannelsList = (
  params?: { status?: string; q?: string; limit?: number; offset?: number },
  signal?: AbortSignal,
) => {
  const query = new URLSearchParams();
  if (params?.status) query.set("status", params.status);
  if (params?.q) query.set("q", params.q);
  if (params?.limit !== undefined) query.set("limit", String(params.limit));
  if (params?.offset !== undefined) query.set("offset", String(params.offset));
  const suffix = query.toString() ? `?${query.toString()}` : "";
  return get<TempChannelAuditListPayload>(`/api/connections/temp-channels${suffix}`, signal);
};
export const tempChannelDetail = (id: string, signal?: AbortSignal) =>
  get<TempChannelAuditDetailPayload>(
    `/api/connections/temp-channels/${encodeURIComponent(id)}`,
    signal,
  );
export const tempChannelDecide = (
  id: string,
  body: { message_id: string; decision: TempChannelDecision; summary: string; body?: string },
) =>
  post<TempChannelDecidePayload>(
    `/api/connections/temp-channels/${encodeURIComponent(id)}/decide`,
    body,
  );
export const tempChannelRotatePeer = (id: string) =>
  post<TempChannelRotatePeerPayload>(
    `/api/connections/temp-channels/${encodeURIComponent(id)}/rotate-peer`,
    {},
  );
export const tempChannelClose = (id: string, body?: { reason?: string }) =>
  post<TempChannelClosePayload>(
    `/api/connections/temp-channels/${encodeURIComponent(id)}/close`,
    body ?? {},
  );
/**
 * `POST /api/connections/<id>/status` — the local configuration
 * check (operator-only). It inspects local configuration only: it
 * sends no provider effect and proves no upstream connectivity.
 */
export const connectionCheck = (id: string) =>
  post<ConnectionPayload>(`/api/connections/${encodeURIComponent(id)}/status`, {});
/**
 * `POST /api/connections/<id>/test` — the approved SMTP no-send login
 * verification (CAD-1065/CAD-1085). Operator-only. Sends exactly the
 * two required expected keys, explicitly including null — no token,
 * secret, host, provider, actor, timeout or recipient. The returned
 * receipt is typed evidence only: a success proves an authenticated
 * login and clean close, never a delivery, sender entitlement or
 * execution authority, and a `stale` receipt is not
 * replacement-current evidence.
 */
export const connectionTest = (
  id: string,
  expected: {
    expected_revision: number | null;
    expected_registration_digest: string | null;
  },
) =>
  post<ConnectionVerificationPayload>(
    `/api/connections/${encodeURIComponent(id)}/test`,
    expected,
  );
