/**
 * One reviewed provider capability (CAD-585/CAD-688): the exact tools,
 * scopes and effect the provider's reviewed contract declares for a
 * versioned capability id. Describes compatibility only — never
 * execution authority.
 */
export interface ConnectionCapability {
  id: string;
  version: number;
  tools: string[];
  scopes: string[];
  effect: string;
  semantics: string;
}

/**
 * One provider's reviewed connection descriptor (CAD-688): how it
 * connects (`enrollment_shapes`), its built-in accounts and the
 * capabilities it declares. `descriptor` is null when the provider
 * has no reviewed metadata — then it stays unavailable.
 */
export interface ConnectionProviderDescriptor {
  schema: number;
  provider: string;
  revision: string;
  enrollment_shapes: string[];
  builtin_accounts: string[];
  capabilities: ConnectionCapability[];
}

/**
 * CAD-1065/CAD-1085: the provider's broker-computed, non-authorizing
 * declaration of whether the approved no-send login verification is
 * offered for it. Optional and untrusted until trusted — absent,
 * unknown, `supported:false` or an inconsistent entry means the
 * operation is unavailable; it is never inferred from the provider
 * name, descriptor shape or a successful local configuration read.
 */
export interface ConnectionVerificationSupport {
  operation: "smtp-login-no-send-v1" | null;
  supported: boolean;
  reason_code: string | null;
}

/** `GET /api/connection-providers` row — one registered provider. */
export interface ConnectionProvider {
  provider: string;
  descriptor: ConnectionProviderDescriptor | null;
  descriptor_available: boolean;
  manifest_status: string;
  reviewed_pin: string | null;
  reported_pin: string | null;
  /** Always false: listing providers never checks the network. */
  network_checked: boolean;
  registration_digest: string | null;
  /** The reviewed connected read this provider serves, or null. */
  read?: {
    slug: string;
    qualified: boolean;
    pinned: boolean;
    projected: boolean;
  } | null;
  verification_support?: ConnectionVerificationSupport | null;
  /** CAD-2428: hosted platform toolkit details. Untrusted wire value — read it only through
   *  `hostedProvider` (connectionsView), which treats a malformed shape as absent. */
  hosted?: unknown;
}

export interface ConnectionProvidersPayload {
  providers: ConnectionProvider[];
}

/**
 * One connection row (CAD-688): an exact provider account in this
 * workspace. `kind` is `builtin` (always present, e.g. Local outbox)
 * or `enrolled` (an operator-enrolled credential). Carries metadata
 * only — never secret bytes.
 */
/** CAD-1085: one metadata-only human credential request. No credential,
 *  fragment, digest or entry-session binding is ever a field here — the
 *  trusted entry page carries the value, never this record. */
/** GET /api/protected-entry — where the trusted credential form lives. */
export interface ProtectedEntry {
  configured: boolean;
  protected: boolean;
  origin: string | null;
  board_origin: string;
}

export interface CredentialRequest {
  request_id: string;
  request_revision: number;
  provider: string;
  verb: "enroll" | "rotate" | "verify";
  connection_id: string | null;
  /** Opaque target account for a fresh enrollment; the connection id for
   *  rotate. Human-facing text is `display_alias`. */
  target_id: string;
  display_alias: string;
  shape:
    | "token"
    | "smtp"
    | "native-model-api-key"
    | "native-model-devin-credentials"
    | null;
  scopes: string[];
  expected_credential_revision: number | null;
  expected_authorization_revision: number | null;
  custody_domain: string;
  custody_epoch: number;
  context_digest: string;
  requester_kind: "operator_cli" | "operator_ui" | "agent";
  requester_participant: string | null;
  conversation_id: string | null;
  target_agent_uid: string | null;
  state: "pending" | "submitting" | "done" | "cancelled" | "expired" | "unknown";
  status: string;
  result_code: string | null;
  result_connection_id?: string | null;
  verification_request_id: string | null;
  /** CAD-1085: server-selected absolute URL of the trusted entry page for
   *  this request. Present only when the deployment has a pinned separate
   *  origin; never built from the current page origin. */
  entry_url?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
  expires_at_ms: number;
  entry_path: string;
  /** Read-only reconciliation; a locked key/advanced epoch is a blocker,
   *  never a success claim. Absent on the create response path only. */
  readiness?: {
    ready: boolean;
    blocker: string | null;
    custody_epoch: number | null;
    context_current: boolean;
  };
  /** CAD-2317: durable one-shot inline chat resume projection. */
  resumed?: boolean;
  resumed_connection_id?: string | null;
  resumed_message_id?: string | null;
}

/** CAD-1085: an agent's durable connection/access projection — metadata
 *  only, plus the daemon's reported custody facts. */
export interface AgentAccess {
  agent: string;
  grants: {
    agent: string;
    platform: string;
    account: string;
    scopes: string[];
    granted_at: number;
    by: string;
  }[];
  connections: Connection[];
  connections_error: string | null;
  custody: {
    configured: boolean;
    unlocked: boolean;
    fenced: boolean;
    isolation: string;
    protected: boolean;
  };
  network_checked: boolean;
  execution_authority: boolean;
}

export interface Connection {
  id: string;
  provider: string;
  account: string;
  kind: "builtin" | "enrolled";
  revision: number | null;
  registration_digest: string | null;
  scopes: string[];
  /** The reviewed connected read this account serves, or null. */
  read?: {
    slug: string;
    qualified: boolean;
    pinned: boolean;
    projected: boolean;
  } | null;
  /**
   * Non-secret SMTP sender projection (CAD-785): transport and
   * verified sender from host custody. Absent for other providers —
   * and never carrying the secret on any provider.
   */
  smtp?: {
    host: string;
    port: number;
    tls_mode: string;
    username: string;
    sender: string;
    sender_name: string;
  } | null;
  /**
   * CAD-1064: true when the record's exchange shape is SMTP, even if the
   * settings cannot be projected. Decide "is this an SMTP sender" from
   * this, never from `smtp` presence.
   */
  smtp_sender?: boolean;
  /** Why `smtp` is null on an SMTP sender — a typed, secret-free code. */
  smtp_error?: "custody_corrupt" | "withheld_leak" | "unavailable" | null;
  status: {
    adapter_registered: boolean;
    descriptor_available: boolean;
    custody_available: boolean;
    manifest_status: string;
    reviewed_pin: string | null;
    reported_pin: string | null;
    execution_authority: boolean;
    network_checked: boolean;
  };
  /** CAD-2317: personal vs shared access & safety policy. */
  policy?: ConnectionPolicy | null;
  /** CAD-2428: hosted platform account details. Untrusted wire value — read it only through
   *  `hostedAccount` (connectionsView), which treats a malformed shape as absent. */
  hosted?: unknown;
  /** AOS-682 / CAD-2556: additive Custom MCP metadata projected on `/api/connections`. */
  custom_mcp?: unknown;
}

export type CustomMcpAuthKind = "auto" | "oauth" | "oauth_static" | "bearer" | "header" | "none";
export type CustomMcpStoredAuthKind = "oauth" | "oauth_static" | "bearer" | "header" | "none";
export type CustomMcpToolMode = "off" | "approval" | "read";
export type CustomMcpStatus = "pending_oauth" | "active" | "auth_expired" | "needs_review" | "revoked";
export type CustomMcpCheckOutcome = "ok" | "changes_found" | "auth_needed" | "error";
export type CustomMcpPendingChange = "new" | "changed" | "removed";

export interface CustomMcpToolPin {
  tool_name: string;
  description: string;
  input_schema: Record<string, unknown>;
  annotations: Record<string, unknown> | null;
  tool_digest: string;
  mode: CustomMcpToolMode;
  auto?: boolean;
  drifted: boolean;
  pending_description: string | null;
  pending_tool_digest: string | null;
  pending_change?: CustomMcpPendingChange | null;
  pending_annotations?: Record<string, unknown> | null;
  updated_at: number;
}

export interface CustomMcpToolsSummary {
  total: number;
  read: number;
  approval: number;
  off: number;
  drifted: number;
}

export interface CustomMcpConnectionSummary {
  id: string;
  name: string;
  endpoint_url: string;
  endpoint_host: string;
  auth_kind: CustomMcpStoredAuthKind;
  auth_hint: string | null;
  oauth_issuer: string | null;
  oauth_scopes: string[];
  oauth_supported_scopes?: string[];
  oauth_account: string | null;
  visibility: "shared" | "personal";
  status: CustomMcpStatus;
  snapshot_revision: number;
  pending_revision: number | null;
  server_name: string | null;
  server_version: string | null;
  server_instructions_digest: string | null;
  has_server_instructions: boolean;
  instructions_drifted: boolean;
  has_agent_guide: boolean;
  agent_guide_source: string | null;
  last_synced_at: number | null;
  last_checked_at?: number | null;
  last_check_outcome?: CustomMcpCheckOutcome | null;
  last_used_at: number | null;
  created_at: number;
  updated_at: number;
  connected_by_you?: boolean;
  standing_read_profile?: string;
  standing_read_access?: "allowed" | "confirm";
  tools_summary: CustomMcpToolsSummary;
  tools?: CustomMcpToolPin[];
  server_instructions?: string | null;
  pending_server_instructions?: string | null;
  agent_guide_md?: string | null;
}

export interface CustomMcpListPayload {
  connections: CustomMcpConnectionSummary[];
  standing_read_profile?: string;
  standing_read_offers?: Array<{ profile: string; endpoint_url: string; required_scopes: string[]; tool_name: string }>;
}

export type CustomMcpOAuthScopeMode = "union" | "replace";

export interface CustomMcpOAuthPermissionDiff {
  scope_mode: CustomMcpOAuthScopeMode;
  previous_scopes: string[];
  requested_scopes: string[];
  added_scopes: string[];
  removed_scopes: string[];
  supported_scopes?: string[];
}

export interface CustomMcpOAuthDiscovery {
  issuer: string | null;
  authorization_host: string;
  registration: "dcr" | "static";
  scopes: string[];
  resource_metadata_url: string | null;
}

export type CustomMcpCreatePayload =
  | { mode: "connected"; connection: CustomMcpConnectionSummary }
  | {
      mode: "oauth_redirect";
      authorization_url: string;
      connection_id: string;
      discovery?: CustomMcpOAuthDiscovery;
      permission_diff?: CustomMcpOAuthPermissionDiff;
    };

export interface CustomMcpOAuthStartPayload {
  authorization_url: string;
  connection_id: string;
  discovery?: CustomMcpOAuthDiscovery;
  permission_diff?: CustomMcpOAuthPermissionDiff;
}

export interface CustomMcpConnectionPayload {
  connection: CustomMcpConnectionSummary;
}

export interface CustomMcpGuideImportPayload {
  markdown: string;
  source_url: string;
  bytes: number;
}

export interface CustomMcpRevokePayload {
  id: string;
  status: string;
}

/** CAD-2428: one published tool an account can run. draft/send always wait for approval. */
export interface HostedTool {
  slug: string;
  label: string;
  effect: "read" | "draft" | "send";
}

/** CAD-2428: the narrowed `Connection.hosted`. */
export interface HostedAccount {
  label: string;
  visibility: "personal" | "shared";
  connectedByYou: boolean;
  connectedAt: number | null;
  lastUsedAt: number | null;
  canChangeVisibility: boolean;
  tools: HostedTool[];
  defaultTarget?: string | null;
}

/** CAD-2428: the narrowed `ConnectionProvider.hosted`. */
export interface HostedProvider {
  label: string;
  tools: HostedTool[];
}

export interface ConnectionPolicy {
  connection_id: string;
  provider: string;
  visibility: "shared" | "personal";
  owner_user_id: string | null;
  is_default: boolean;
  write_mode: "ask_approval" | "read_only";
  allow_external_triggers: boolean;
  allowed_agents: string[];
  policy_revision: number;
  updated_at: number;
}

export interface ConnectionsPayload {
  connections: Connection[];
  /** CAD-1126: enrolled SMTP senders send through the hosted
   *  `smtp.internal` pass-through (a hosted workspace). */
  hosted_smtp?: boolean;
  /** The list is partial: the board couldn't reach the platform's accounts. */
  connections_unavailable?: { code?: string; message?: string };
}

export interface ConnectionPayload {
  connection: Connection;
}

/** One exact Search Console property the account can read. */
export interface ConnectionSite {
  site_url: string;
  permission_level: string;
}

/** `GET /api/connections/<id>/sites` — exact properties and the current pin. */
export interface ConnectionSitesPayload {
  sites: ConnectionSite[];
  selected: string | null;
}

/** `POST /api/connections/<id>/site` — the newly pinned property. */
export interface ConnectionSitePayload {
  site: ConnectionSite;
}

/** Calendar-only setup on the hosted board; account and provider credentials never cross it. */
export interface CalendarBoardSetup {
  availability: "available" | "disabled" | "unavailable";
  can_share: boolean;
  personal: CalendarSetupConnection | null;
  shared: CalendarSetupConnection | null;
}

interface CalendarSetupConnection {
  id: string;
  status: "active" | "pending" | "expired" | "error";
  selected_calendar: string | null;
}

/** Provider asset kinds supported by `/api/connections/<id>/assets`. */
export type ConnectionAssetKind =
  | "search_console_site"
  | "meta_ad_account"
  | "google_ads_customer"
  | "google_calendar";

/** One selectable provider asset returned by `GET /api/connections/<id>/assets`. */
export interface ConnectionAsset {
  value: string;
  label: string;
  permission: string;
  selectable: boolean;
  currency?: string;
  timezone?: string;
}

/** `GET /api/connections/<id>/assets` — live assets and current connection-level pin. */
export interface ConnectionAssetsPayload {
  kind: ConnectionAssetKind;
  assets: ConnectionAsset[];
  selected: string | null;
}

/** One pinned provider asset returned by `POST /api/connections/<id>/asset`. */
export interface ConnectionAssetSelection {
  kind: ConnectionAssetKind;
  value: string;
  label: string;
  permission: string | null;
}

/** `POST /api/connections/<id>/asset` — the newly pinned provider asset. */
export interface ConnectionAssetPayload {
  asset: ConnectionAssetSelection;
}

/**
 * CAD-1065/CAD-1085: the approved SMTP no-send login check's closed
 * failure code — the stage the check stopped at, never provider or
 * credential text.
 */
export type ConnectionVerificationFailureCode =
  | "unsupported_provider"
  | "unsupported_deployment"
  | "unsupported_custody"
  | "stale_connection"
  | "configuration_unavailable"
  | "custody_unavailable"
  | "busy"
  | "dns_failed"
  | "destination_refused"
  | "connect_failed"
  | "tls_failed"
  | "auth_failed"
  | "timeout"
  | "quit_failed"
  | "verification_failed";

/** The step the verification was in when it stopped. */
export type ConnectionVerificationFailureStep =
  | "admission"
  | "configuration"
  | "dns"
  | "connect"
  | "tls"
  | "auth"
  | "quit";

/**
 * `POST /api/connections/<id>/test` receipt (CAD-1065/CAD-1085). All
 * fields are required; the email/delivery/sender-entitlement/execution
 * flags are always exactly `false` — a verification proves only an
 * authenticated login, never a delivery, sender entitlement or
 * execution authority. Timestamps are daemon UTC RFC3339 diagnostics,
 * not a lease/TTL. A `stale` result describes the request's identity,
 * not the current connection; `revision`/`registration_digest` carry
 * the SERVER-current tuple so the UI can tell it is stale.
 */
export interface ConnectionVerificationReceipt {
  schema: 1;
  operation: "smtp-login-no-send-v1";
  connection_id: string;
  revision: number | null;
  registration_digest: string | null;
  started_at: string;
  completed_at: string;
  status: "success" | "failed" | "unsupported" | "stale";
  network_attempted: boolean;
  authentication_verified: boolean;
  email_sent: false;
  delivery_verified: false;
  sender_entitlement_verified: false;
  execution_authority: false;
  failure: {
    code: ConnectionVerificationFailureCode;
    step: ConnectionVerificationFailureStep;
  } | null;
}

/** The typed envelope `POST /api/connections/<id>/test` returns. */
export interface ConnectionVerificationPayload {
  verification: ConnectionVerificationReceipt;
}
