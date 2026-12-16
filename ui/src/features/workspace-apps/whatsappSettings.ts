import { ApiError, errorMessage, errorRequestId } from "../../lib/apiError";
import {
  onPrivateSessionReset,
  privateFetch,
  withPrivateOperation,
} from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";

export type WhatsAppProvider = "linked" | "official";

export type LinkedWhatsAppState =
  | "idle"
  | "connecting"
  | "pairing"
  | "connected"
  | "stopped"
  | "disconnected"
  | "reauthorization_required"
  | "not_granted";

export type LinkedWhatsAppFailureReason =
  | "pair_error"
  | "qr_timeout"
  | "rate_limited"
  | "client_outdated"
  | "no_multidevice";

export type LinkedWhatsAppSnapshot =
  | {
      available: true;
      granted: boolean;
      state: LinkedWhatsAppState;
      connected: boolean;
      qr: string | null;
      pairing_code?: string | null;
      pairing_code_updated_at?: number | null;
      has_credentials?: boolean;
      qr_seq?: number | null;
      qr_updated_at?: number | null;
      last_failure_reason?: LinkedWhatsAppFailureReason | null;
    }
  | {
      available: false;
      granted: boolean;
      error_code: string;
    };

export type LinkedResetOtpChallenge = {
  challenge_id: string;
  expires_at: number;
  email_hint: string;
};

export type OfficialWhatsAppWebhook = {
  subscribed: boolean | null;
  status: number | null;
  error: string | null;
  fields: string[];
};

export type OfficialWhatsAppSnapshot =
  | {
      available: true;
      enabled: boolean;
      paused: boolean;
      connected: boolean;
      binding_status: string;
      company_name: string | null;
      display_phone_number: string | null;
      verified_name: string | null;
      waba_id: string | null;
      phone_number_id: string | null;
      webhook: OfficialWhatsAppWebhook | null;
      observed_at: string | null;
    }
  | {
      available: false;
      error_code: string;
    };

export type WhatsAppSettingsSnapshot = {
  viewer_role: "owner" | "member";
  active_provider: WhatsAppProvider | null;
  reply_mode: "copilot" | "human-only";
  settings_revision: number | null;
  linked: LinkedWhatsAppSnapshot;
  official: OfficialWhatsAppSnapshot;
};

export type WhatsAppProviderSaveResult = {
  active_provider: WhatsAppProvider;
  reply_mode: "copilot" | "human-only";
  settings_revision: number;
};

export type OfficialConnectResult = {
  url: string;
  expires_at: string | null;
};

export type OfficialWhatsAppActionName =
  | "connect"
  | "start"
  | "stop"
  | "rescope"
  | "disconnect";

export type WabaChatMode = "off" | "read_only" | "mention" | "assist" | "auto";
export type WabaRuleScope = "chat" | "channel" | "tag" | "default";
export type WabaUnknownFallback = "acknowledge" | "silent";

export type WabaChatRuleView = {
  rule_id: string;
  scope: WabaRuleScope;
  scope_key: string;
  mode: WabaChatMode;
  label: string | null;
  mention_aliases: string[];
  updated_by: string;
  updated_at: number;
};

export type WabaChatPauseView = {
  conversation_id: string;
  paused_until_ms: number;
  reason: string;
  paused_by: string;
  updated_at: number;
};

export type WabaAiPolicyView = {
  unknown_fallback: WabaUnknownFallback;
  acknowledge_template: string;
  escalation_channel: string | null;
  updated_by: string;
  updated_at: number;
};

export type WabaRoutineSummary = {
  id: string;
  name: string;
  agent_alias: string;
  status: string;
  auto_reply_tool_enabled: boolean;
};

export type WabaAiControlState = {
  viewer_role: "owner" | "member";
  rules: WabaChatRuleView[];
  pauses: WabaChatPauseView[];
  policy: WabaAiPolicyView | null;
  routines: WabaRoutineSummary[];
};

export type WabaDebugTraceView = {
  trace_id: string;
  created_at_ms: number;
  kind: string;
  conversation_id: string;
  payload: Record<string, unknown>;
};

export type WabaDebugStatusView = {
  viewer_role: "owner";
  active_provider: WhatsAppProvider | null;
  rules: WabaChatRuleView[];
  pauses: WabaChatPauseView[];
  policy: WabaAiPolicyView | null;
  routines: WabaRoutineSummary[];
  traces: WabaDebugTraceView[];
};

export type WabaDebugTriggerInput =
  | {
      action: "simulate_inbound";
      preset?: "known" | "unknown" | "custom";
      message?: string;
      conversation_id?: string;
      sender?: string;
      provider?: WhatsAppProvider | null;
      dry_run?: boolean;
    }
  | {
      action: "simulate_human_reply";
      conversation_id?: string;
    }
  | {
      action: "clear";
    };

export type WabaDebugTriggerResult = {
  ok: true;
  action: string;
  dry_run?: boolean;
  clearedPauses?: number;
  clearedTraces?: number;
  pause?: WabaChatPauseView;
  gate?: {
    action: "allow" | "suppress";
    reason: string;
    effectiveMode: WabaChatMode | null;
    readOnly: boolean;
  };
  policy?: WabaAiPolicyView;
  routines?: WabaRoutineSummary[];
  simulated_outcome?: string;
  delivery_result?: {
    ok: boolean;
    matched?: number;
    results?: Array<{ routineId: string; status: string; reason?: string }>;
  };
  trace?: WabaDebugTraceView;
};

export class WhatsAppActionUncertainError extends Error {
  constructor(message = "The request timed out before confirmation.") {
    super(message);
    this.name = "WhatsAppActionUncertainError";
  }
}

const INSTALL_ID = /^[A-Za-z0-9_-]{1,128}$/;
const LINKED_STATES = new Set<string>([
  "idle",
  "connecting",
  "pairing",
  "connected",
  "stopped",
  "disconnected",
  "reauthorization_required",
  "not_granted",
]);
const LINKED_FAILURE_REASONS = new Set<string>([
  "pair_error",
  "qr_timeout",
  "rate_limited",
  "client_outdated",
  "no_multidevice",
]);
const MUTATION_TIMEOUT_MS = 20_000;
const LINKED_START_TIMEOUT_MS = 45_000;

const unsupportedInstalls = new Set<string>();
onPrivateSessionReset(() => {
  unsupportedInstalls.clear();
});

export function markWhatsAppSettingsUnsupported(installId: string): void {
  if (INSTALL_ID.test(installId)) unsupportedInstalls.add(installId);
}

export function isMarkedWhatsAppSettingsUnsupported(installId: string): boolean {
  return unsupportedInstalls.has(installId);
}

export function isWhatsAppSettingsUnsupported(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 404 || error.status === 501);
}

export function parseWhatsAppModeParam(value: string | null): WhatsAppProvider | null {
  if (value === "linked" || value === "official") return value;
  return null;
}

function assertSafeInstallId(installId: string): string {
  if (!INSTALL_ID.test(installId)) {
    throw new Error("Invalid WhatsApp app installation id.");
  }
  return encodeURIComponent(installId);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function errorCodeOf(body: unknown): string | undefined {
  if (!isRecord(body)) return undefined;
  if (typeof body.code === "string") return body.code;
  const nested = body.error;
  return isRecord(nested) && typeof nested.code === "string" ? nested.code : undefined;
}

function buildApiError(body: unknown, response: Response, fallback: string): ApiError {
  return new ApiError(errorMessage(body, fallback), response.status, {
    code: errorCodeOf(body),
    requestId: errorRequestId(body, response),
  });
}

function parseHttpsUrl(raw: unknown): string | null {
  if (typeof raw !== "string" || !raw.trim()) return null;
  try {
    const url = new URL(raw);
    if (url.protocol !== "https:" || url.username || url.password) return null;
    return url.href;
  } catch {
    return null;
  }
}

export function parseLinkedSnapshot(
  raw: unknown,
  viewerRole: "owner" | "member",
): LinkedWhatsAppSnapshot {
  if (!isRecord(raw) || typeof raw.available !== "boolean") {
    throw new Error("Invalid Linked WhatsApp status payload.");
  }
  if (!raw.available) {
    return {
      available: false,
      granted: raw.granted !== false,
      error_code: typeof raw.error_code === "string" ? raw.error_code : "capability_unavailable",
    };
  }
  if (
    typeof raw.state !== "string" ||
    !LINKED_STATES.has(raw.state) ||
    typeof raw.granted !== "boolean" ||
    typeof raw.connected !== "boolean"
  ) {
    throw new Error("Invalid Linked WhatsApp status payload.");
  }
  const state = raw.state as LinkedWhatsAppState;
  const granted = raw.granted;
  const connected = raw.connected;
  const qr =
    viewerRole === "owner" &&
    granted &&
    state === "pairing" &&
    typeof raw.qr === "string" &&
    raw.qr.length > 0
      ? raw.qr
      : null;
  const hasCredentials =
    typeof raw.has_credentials === "boolean" ? raw.has_credentials : undefined;
  const qrSeq =
    viewerRole === "owner" &&
    granted &&
    state === "pairing" &&
    typeof raw.qr_seq === "number" &&
    Number.isSafeInteger(raw.qr_seq) &&
    raw.qr_seq >= 0
      ? raw.qr_seq
      : null;
  const qrUpdatedAt =
    viewerRole === "owner" &&
    granted &&
    state === "pairing" &&
    typeof raw.qr_updated_at === "number" &&
    Number.isSafeInteger(raw.qr_updated_at) &&
    raw.qr_updated_at >= 0
      ? raw.qr_updated_at
      : null;
  const pairingCode =
    viewerRole === "owner" &&
    granted &&
    state === "pairing" &&
    typeof raw.pairing_code === "string" &&
    raw.pairing_code.length > 0 &&
    raw.pairing_code.length <= 32
      ? raw.pairing_code
      : null;
  const pairingCodeUpdatedAt =
    pairingCode !== null &&
    typeof raw.pairing_code_updated_at === "number" &&
    Number.isSafeInteger(raw.pairing_code_updated_at) &&
    raw.pairing_code_updated_at >= 0
      ? raw.pairing_code_updated_at
      : null;
  const lastFailureReason =
    viewerRole === "owner" &&
    granted &&
    typeof raw.last_failure_reason === "string" &&
    LINKED_FAILURE_REASONS.has(raw.last_failure_reason)
      ? (raw.last_failure_reason as LinkedWhatsAppFailureReason)
      : null;
  return {
    available: true,
    granted,
    state,
    connected,
    qr,
    ...(pairingCode !== null ? { pairing_code: pairingCode } : {}),
    ...(pairingCodeUpdatedAt !== null ? { pairing_code_updated_at: pairingCodeUpdatedAt } : {}),
    ...(hasCredentials !== undefined ? { has_credentials: hasCredentials } : {}),
    ...(qrSeq !== null ? { qr_seq: qrSeq } : {}),
    ...(qrUpdatedAt !== null ? { qr_updated_at: qrUpdatedAt } : {}),
    ...(lastFailureReason !== null ? { last_failure_reason: lastFailureReason } : {}),
  };
}

export function parseOfficialSnapshot(raw: unknown): OfficialWhatsAppSnapshot {
  if (!isRecord(raw) || typeof raw.available !== "boolean") {
    throw new Error("Invalid Official WhatsApp status payload.");
  }
  if (!raw.available) {
    return {
      available: false,
      error_code: typeof raw.error_code === "string" ? raw.error_code : "capability_unavailable",
    };
  }
  const webhookRaw = isRecord(raw.webhook) ? raw.webhook : null;
  const webhook: OfficialWhatsAppWebhook | null = webhookRaw
    ? {
        subscribed: typeof webhookRaw.subscribed === "boolean" ? webhookRaw.subscribed : null,
        status: typeof webhookRaw.status === "number" ? webhookRaw.status : null,
        error: typeof webhookRaw.error === "string" ? webhookRaw.error : null,
        fields: Array.isArray(webhookRaw.fields)
          ? webhookRaw.fields.filter((f): f is string => typeof f === "string")
          : [],
      }
    : null;
  const enabled = raw.enabled !== false;
  return {
    available: true,
    enabled,
    paused: typeof raw.paused === "boolean" ? raw.paused : !enabled,
    connected: raw.connected === true,
    binding_status: typeof raw.binding_status === "string" ? raw.binding_status : "none",
    company_name: typeof raw.company_name === "string" ? raw.company_name : null,
    display_phone_number:
      typeof raw.display_phone_number === "string" ? raw.display_phone_number : null,
    verified_name: typeof raw.verified_name === "string" ? raw.verified_name : null,
    waba_id: typeof raw.waba_id === "string" ? raw.waba_id : null,
    phone_number_id: typeof raw.phone_number_id === "string" ? raw.phone_number_id : null,
    webhook,
    observed_at: typeof raw.observed_at === "string" ? raw.observed_at : null,
  };
}

function parseSettingsSnapshot(raw: unknown): WhatsAppSettingsSnapshot {
  if (
    !isRecord(raw) ||
    (raw.viewer_role !== "owner" && raw.viewer_role !== "member") ||
    (raw.active_provider !== null &&
      raw.active_provider !== undefined &&
      raw.active_provider !== "linked" &&
      raw.active_provider !== "official")
  ) {
    throw new Error("Invalid WhatsApp settings response.");
  }
  const viewerRole = raw.viewer_role;
  const activeProvider = raw.active_provider ?? null;
  const replyMode = raw.reply_mode === "human-only" ? "human-only" : "copilot";
  const settingsRevision =
    typeof raw.settings_revision === "number" &&
    Number.isSafeInteger(raw.settings_revision) &&
    raw.settings_revision >= 1
      ? raw.settings_revision
      : null;
  return {
    viewer_role: viewerRole,
    active_provider: activeProvider,
    reply_mode: replyMode,
    settings_revision: settingsRevision,
    linked: parseLinkedSnapshot(raw.linked, viewerRole),
    official: parseOfficialSnapshot(raw.official),
  };
}

export async function readWhatsAppSettings(
  installId: string,
  signal?: AbortSignal,
): Promise<WhatsAppSettingsSnapshot> {
  const safeId = assertSafeInstallId(installId);
  return withPrivateOperation(async (operation) => {
    const response = await privateFetch(
      `/api/apps/${safeId}/whatsapp-settings`,
      {
        credentials: "same-origin",
        cache: "no-store",
        headers: sessionHeaders(),
      },
      operation,
    );
    const body: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) {
      throw buildApiError(body, response, "Could not load WhatsApp settings.");
    }
    return parseSettingsSnapshot(body);
  }, signal);
}

export async function readLinkedWhatsAppStatus(
  installId: string,
  signal?: AbortSignal,
): Promise<{ viewer_role: "owner" | "member"; linked: LinkedWhatsAppSnapshot }> {
  const safeId = assertSafeInstallId(installId);
  try {
    return await withPrivateOperation(async (operation) => {
      const response = await privateFetch(
        `/api/apps/${safeId}/whatsapp-settings/linked`,
        {
          credentials: "same-origin",
          cache: "no-store",
          headers: sessionHeaders(),
        },
        operation,
      );
      const body: unknown = await response.json().catch(() => null);
      operation.assertCurrent();
      if (!response.ok) {
        throw buildApiError(body, response, "Could not load Linked WhatsApp status.");
      }
      if (
        !isRecord(body) ||
        (body.viewer_role !== "owner" && body.viewer_role !== "member")
      ) {
        throw new Error("Invalid Linked WhatsApp status payload.");
      }
      return {
        viewer_role: body.viewer_role,
        linked: parseLinkedSnapshot(body.linked, body.viewer_role),
      };
    }, signal);
  } catch (err) {
    if (isWhatsAppSettingsUnsupported(err)) {
      const full = await readWhatsAppSettings(installId, signal);
      return { viewer_role: full.viewer_role, linked: full.linked };
    }
    throw err;
  }
}

export async function saveWhatsAppProvider(
  installId: string,
  provider: WhatsAppProvider,
  expectedRevision: number | null,
  opts?: { timeoutMs?: number },
): Promise<WhatsAppProviderSaveResult> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/provider`,
    "PUT",
    { provider, expected_revision: expectedRevision },
    (body) => {
      if (
        !isRecord(body) ||
        (body.active_provider !== "linked" && body.active_provider !== "official") ||
        typeof body.settings_revision !== "number"
      ) {
        throw new Error("Invalid provider update response.");
      }
      return {
        active_provider: body.active_provider,
        reply_mode: body.reply_mode === "human-only" ? "human-only" : "copilot",
        settings_revision: body.settings_revision,
      };
    },
    "Could not save WhatsApp mode.",
    opts?.timeoutMs,
  );
}

export async function runLinkedWhatsAppAction(
  installId: string,
  action: "start" | "stop" | "reset",
  opts?: { timeoutMs?: number },
): Promise<LinkedWhatsAppSnapshot> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/linked/${action}`,
    "POST",
    {},
    (body) => {
      if (!isRecord(body)) throw new Error("Invalid Linked WhatsApp response.");
      return parseLinkedSnapshot(body.linked, "owner");
    },
    "Could not update Linked WhatsApp device.",
    opts?.timeoutMs ?? (action === "start" ? LINKED_START_TIMEOUT_MS : MUTATION_TIMEOUT_MS),
  );
}

export async function requestLinkedWhatsAppPairingCode(
  installId: string,
  phoneNumber: string,
  opts?: { timeoutMs?: number },
): Promise<LinkedWhatsAppSnapshot> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/linked/pair-code`,
    "POST",
    { phone_number: phoneNumber },
    (body) => {
      if (!isRecord(body)) throw new Error("Invalid Linked WhatsApp response.");
      return parseLinkedSnapshot(body.linked, "owner");
    },
    "Could not generate WhatsApp pairing code.",
    opts?.timeoutMs ?? LINKED_START_TIMEOUT_MS,
  );
}

export async function fetchHomeWhatsAppOnboarding(opts?: {
  signal?: AbortSignal;
  timeoutMs?: number;
}): Promise<{ viewer_role: "owner" | "member"; linked: LinkedWhatsAppSnapshot } | null> {
  try {
    return await withPrivateOperation(async (operation) => {
      const response = await privateFetch(
        "/api/whatsapp-onboarding/linked",
        {
          credentials: "same-origin",
          cache: "no-store",
          headers: sessionHeaders(),
        },
        operation,
      );
      if (response.status === 404 || response.status === 501) return null;
      const body: unknown = await response.json().catch(() => null);
      operation.assertCurrent();
      if (!response.ok) {
        throw buildApiError(body, response, "Could not load Linked WhatsApp status.");
      }
      if (!isRecord(body) || (body.viewer_role !== "owner" && body.viewer_role !== "member")) {
        throw new Error("Invalid Linked WhatsApp response.");
      }
      return {
        viewer_role: body.viewer_role,
        linked: parseLinkedSnapshot(body.linked, body.viewer_role),
      };
    }, opts?.signal);
  } catch (err) {
    if (err instanceof ApiError && (err.status === 404 || err.status === 501)) {
      return null;
    }
    throw err;
  }
}

export async function runHomeWhatsAppOnboardingAction(
  action: "start" | "stop" | "reset",
  opts?: { timeoutMs?: number },
): Promise<LinkedWhatsAppSnapshot> {
  return postJsonMutation(
    `/api/whatsapp-onboarding/linked/${action}`,
    "POST",
    {},
    (body) => {
      if (!isRecord(body)) throw new Error("Invalid Linked WhatsApp response.");
      return parseLinkedSnapshot(body.linked, "owner");
    },
    "Could not update Linked WhatsApp device.",
    opts?.timeoutMs ?? (action === "start" ? LINKED_START_TIMEOUT_MS : MUTATION_TIMEOUT_MS),
  );
}

export async function requestHomeWhatsAppPairingCode(
  phoneNumber: string,
  opts?: { timeoutMs?: number },
): Promise<LinkedWhatsAppSnapshot> {
  return postJsonMutation(
    "/api/whatsapp-onboarding/linked/pair-code",
    "POST",
    { phone_number: phoneNumber },
    (body) => {
      if (!isRecord(body)) throw new Error("Invalid Linked WhatsApp response.");
      return parseLinkedSnapshot(body.linked, "owner");
    },
    "Could not generate WhatsApp pairing code.",
    opts?.timeoutMs ?? LINKED_START_TIMEOUT_MS,
  );
}

export async function sendLinkedResetCode(): Promise<LinkedResetOtpChallenge> {
  return postJsonMutation(
    "/api/approvals/step-up/send",
    "POST",
    {},
    (body) => {
      if (
        !isRecord(body) ||
        typeof body.challenge_id !== "string" ||
        !body.challenge_id ||
        typeof body.expires_at !== "number"
      ) {
        throw new Error("Invalid verification challenge response.");
      }
      return {
        challenge_id: body.challenge_id,
        expires_at: body.expires_at,
        email_hint: typeof body.email_hint === "string" ? body.email_hint : "",
      };
    },
    "Could not send verification code.",
  );
}

export async function resetLinkedConversations(
  installId: string,
  input: { challengeId: string; code: string },
  opts?: { timeoutMs?: number },
): Promise<{ cleared_conversations: number }> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/linked/reset-conversations`,
    "POST",
    { challenge_id: input.challengeId, code: input.code },
    (body) => {
      if (!isRecord(body) || body.ok !== true) {
        throw new Error("Invalid reset conversations response.");
      }
      return {
        cleared_conversations:
          typeof body.cleared_conversations === "number" &&
          Number.isSafeInteger(body.cleared_conversations) &&
          body.cleared_conversations >= 0
            ? body.cleared_conversations
            : 0,
      };
    },
    "Could not reset Linked WhatsApp conversations.",
    opts?.timeoutMs,
  );
}

export async function runOfficialWhatsAppAction(
  installId: string,
  action: OfficialWhatsAppActionName,
  opts?: { timeoutMs?: number; returnTo?: string },
): Promise<{
  connect?: OfficialConnectResult;
  official?: OfficialWhatsAppSnapshot;
  disconnected?: boolean;
  favcrm_revoked?: boolean;
}> {
  const safeId = assertSafeInstallId(installId);
  const payload: Record<string, string> = {};
  if (action === "connect" && opts?.returnTo) payload.return_to = opts.returnTo;
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/official/${action}`,
    "POST",
    payload,
    (body) => {
      if (!isRecord(body)) throw new Error("Invalid Official WhatsApp response.");
      if (action === "connect") {
        const safeUrl = parseHttpsUrl(body.url);
        if (!safeUrl) {
          throw new Error("Missing or unsafe Official WhatsApp authorization link.");
        }
        return {
          connect: {
            url: safeUrl,
            expires_at: typeof body.expires_at === "string" ? body.expires_at : null,
          },
        };
      }
      if (action === "disconnect") {
        return {
          disconnected: body.disconnected === true,
          favcrm_revoked: body.favcrm_revoked === true,
          official: parseOfficialSnapshot(body.official),
        };
      }
      return {
        official: parseOfficialSnapshot(body.official),
      };
    },
    "Could not update Official WhatsApp connection.",
    opts?.timeoutMs,
  );
}

async function postJsonMutation<T>(
  path: string,
  method: "POST" | "PUT" | "DELETE",
  payload: object | null,
  parse: (body: unknown) => T,
  fallbackError: string,
  timeoutMs = MUTATION_TIMEOUT_MS,
): Promise<T> {
  const timeout = new AbortController();
  const timer = setTimeout(() => timeout.abort(), timeoutMs);
  try {
    return await withPrivateOperation(async (operation) => {
      let response: Response;
      try {
        response = await privateFetch(
          path,
          {
            method,
            credentials: "same-origin",
            cache: "no-store",
            headers: {
              ...(payload !== null ? { "Content-Type": "application/json" } : {}),
              "X-Cadence-Board": "1",
              ...sessionHeaders(),
            },
            ...(payload !== null ? { body: JSON.stringify(payload) } : {}),
          },
          operation,
        );
      } catch (err) {
        if (timeout.signal.aborted) {
          throw new WhatsAppActionUncertainError();
        }
        if (err instanceof TypeError) {
          throw new WhatsAppActionUncertainError("Connection dropped before confirmation.");
        }
        throw err;
      }
      const body: unknown = await response.json().catch(() => null);
      operation.assertCurrent();
      if (!response.ok) {
        throw buildApiError(body, response, fallbackError);
      }
      return parse(body);
    }, timeout.signal);
  } catch (err) {
    if (timeout.signal.aborted) {
      throw new WhatsAppActionUncertainError();
    }
    throw err;
  } finally {
    clearTimeout(timer);
  }
}

export function shouldShowLinkedIdleNudge(
  snapshot: WhatsAppSettingsSnapshot,
  focusedMode: WhatsAppProvider,
  dismissed: boolean,
): boolean {
  if (dismissed || snapshot.viewer_role !== "owner" || focusedMode !== "official") return false;
  if (!snapshot.linked.available || !snapshot.linked.granted) return false;
  return (
    snapshot.linked.state === "connected" ||
    snapshot.linked.state === "pairing" ||
    snapshot.linked.state === "connecting"
  );
}

export function whatsappSettingsSummary(snapshot: WhatsAppSettingsSnapshot): {
  activeMode: WhatsAppProvider | null;
  statusTone: "ok" | "warn" | "bad" | "muted";
  statusLabel: string;
} {
  const activeMode = snapshot.active_provider;
  if (activeMode === "official") {
    if (!snapshot.official.available) {
      return { activeMode, statusTone: "warn", statusLabel: "Status unavailable" };
    }
    if (snapshot.official.paused) {
      return { activeMode, statusTone: "muted", statusLabel: "Paused" };
    }
    if (snapshot.official.connected) {
      return { activeMode, statusTone: "ok", statusLabel: "Connected" };
    }
    return { activeMode, statusTone: "muted", statusLabel: "Not connected" };
  }
  if (activeMode === "linked") {
    if (!snapshot.linked.available) {
      return { activeMode, statusTone: "warn", statusLabel: "Status unavailable" };
    }
    switch (snapshot.linked.state) {
      case "connected":
        return { activeMode, statusTone: "ok", statusLabel: "Connected" };
      case "pairing":
      case "connecting":
      case "disconnected":
        return { activeMode, statusTone: "warn", statusLabel: "Connecting" };
      case "stopped":
        return snapshot.linked.has_credentials === false
          ? { activeMode, statusTone: "muted", statusLabel: "Not linked" }
          : { activeMode, statusTone: "muted", statusLabel: "Paused" };
      case "reauthorization_required":
        return { activeMode, statusTone: "bad", statusLabel: "Needs re-link" };
      case "not_granted":
        return { activeMode, statusTone: "muted", statusLabel: "Not enabled" };
      default:
        return { activeMode, statusTone: "muted", statusLabel: "Not linked" };
    }
  }
  return { activeMode: null, statusTone: "muted", statusLabel: "Not set" };
}

function parseAiPolicy(raw: unknown): WabaAiPolicyView | null {
  if (!isRecord(raw)) return null;
  if (raw.unknown_fallback !== "acknowledge" && raw.unknown_fallback !== "silent") return null;
  return {
    unknown_fallback: raw.unknown_fallback,
    acknowledge_template: typeof raw.acknowledge_template === "string" ? raw.acknowledge_template : "",
    escalation_channel: typeof raw.escalation_channel === "string" ? raw.escalation_channel : null,
    updated_by: typeof raw.updated_by === "string" ? raw.updated_by : "",
    updated_at: typeof raw.updated_at === "number" ? raw.updated_at : 0,
  };
}

export async function readWabaAiControlState(
  installId: string,
  signal?: AbortSignal,
): Promise<WabaAiControlState | null> {
  const safeId = assertSafeInstallId(installId);
  try {
    return await withPrivateOperation(async (operation) => {
      const response = await privateFetch(
        `/api/apps/${safeId}/whatsapp-settings/ai-rules`,
        {
          credentials: "same-origin",
          cache: "no-store",
          headers: sessionHeaders(),
        },
        operation,
      );
      const body: unknown = await response.json().catch(() => null);
      operation.assertCurrent();
      if (!response.ok) {
        if (response.status === 404 || response.status === 501) return null;
        throw buildApiError(body, response, "Could not load WABA AI settings.");
      }
      if (!isRecord(body) || (body.viewer_role !== "owner" && body.viewer_role !== "member")) {
        throw new Error("Invalid WABA AI settings payload.");
      }
      return {
        viewer_role: body.viewer_role,
        rules: Array.isArray(body.rules) ? (body.rules as WabaChatRuleView[]) : [],
        pauses: Array.isArray(body.pauses) ? (body.pauses as WabaChatPauseView[]) : [],
        policy: parseAiPolicy(body.policy),
        routines: Array.isArray(body.routines) ? (body.routines as WabaRoutineSummary[]) : [],
      };
    }, signal);
  } catch (err) {
    if (isWhatsAppSettingsUnsupported(err)) return null;
    throw err;
  }
}

export async function upsertWabaAiRule(
  installId: string,
  input: {
    scope: WabaRuleScope;
    scope_key?: string;
    mode: WabaChatMode;
    label?: string | null;
    mention_aliases?: string[];
  },
): Promise<WabaChatRuleView> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/ai-rules`,
    "PUT",
    input,
    (body) => {
      if (!isRecord(body) || !isRecord(body.rule)) throw new Error("Invalid AI rule response.");
      return body.rule as WabaChatRuleView;
    },
    "Could not save WhatsApp AI rule.",
  );
}

export async function deleteWabaAiRule(installId: string, ruleId: string): Promise<void> {
  const safeId = assertSafeInstallId(installId);
  await postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/ai-rules/${encodeURIComponent(ruleId)}`,
    "DELETE",
    null,
    () => true,
    "Could not delete WhatsApp AI rule.",
  );
}

export async function saveWabaAiPolicy(
  installId: string,
  input: {
    unknown_fallback: WabaUnknownFallback;
    acknowledge_template?: string;
    escalation_channel?: string | null;
  },
): Promise<WabaAiPolicyView> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/ai-policy`,
    "PUT",
    input,
    (body) => {
      if (!isRecord(body)) throw new Error("Invalid AI policy response.");
      const policy = parseAiPolicy(body.policy);
      if (!policy) throw new Error("Invalid AI policy payload.");
      return policy;
    },
    "Could not save unknown-question fallback policy.",
  );
}

export async function setWabaChatPause(
  installId: string,
  conversationId: string,
  input: { action: "pause" | "resume"; duration_minutes?: number; reason?: string },
): Promise<{ paused: boolean; pause: WabaChatPauseView | null }> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/chats/${encodeURIComponent(conversationId)}/pause`,
    "POST",
    input,
    (body) => {
      if (!isRecord(body) || typeof body.paused !== "boolean") {
        throw new Error("Invalid chat pause response.");
      }
      return {
        paused: body.paused,
        pause: isRecord(body.pause) ? (body.pause as WabaChatPauseView) : null,
      };
    },
    "Could not update AI pause status.",
  );
}

export async function readWabaDebugStatus(
  installId: string,
  signal?: AbortSignal,
): Promise<WabaDebugStatusView | null> {
  const safeId = assertSafeInstallId(installId);
  try {
    return await withPrivateOperation(async (operation) => {
      const response = await privateFetch(
        `/api/apps/${safeId}/whatsapp-settings/debug/status`,
        {
          credentials: "same-origin",
          cache: "no-store",
          headers: sessionHeaders(),
        },
        operation,
      );
      const body: unknown = await response.json().catch(() => null);
      operation.assertCurrent();
      if (!response.ok) {
        if (response.status === 404 || response.status === 501) return null;
        throw buildApiError(body, response, "Could not load WABA debug status.");
      }
      if (!isRecord(body)) throw new Error("Invalid WABA debug status payload.");
      return {
        viewer_role: "owner",
        active_provider:
          body.active_provider === "linked" || body.active_provider === "official"
            ? body.active_provider
            : null,
        rules: Array.isArray(body.rules) ? (body.rules as WabaChatRuleView[]) : [],
        pauses: Array.isArray(body.pauses) ? (body.pauses as WabaChatPauseView[]) : [],
        policy: parseAiPolicy(body.policy),
        routines: Array.isArray(body.routines) ? (body.routines as WabaRoutineSummary[]) : [],
        traces: Array.isArray(body.traces) ? (body.traces as WabaDebugTraceView[]) : [],
      };
    }, signal);
  } catch (err) {
    if (isWhatsAppSettingsUnsupported(err)) return null;
    throw err;
  }
}

export async function triggerWabaDebug(
  installId: string,
  input: WabaDebugTriggerInput,
): Promise<WabaDebugTriggerResult> {
  const safeId = assertSafeInstallId(installId);
  return postJsonMutation(
    `/api/apps/${safeId}/whatsapp-settings/debug/trigger`,
    "POST",
    input,
    (body) => {
      if (!isRecord(body) || body.ok !== true) throw new Error("Invalid WABA debug response.");
      return body as WabaDebugTriggerResult;
    },
    "Could not run WABA debug trigger.",
  );
}
