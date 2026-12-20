import { ApiError } from "../../lib/apiError";
import { privateFetch, withPrivateOperation } from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";
import {
  isOrgAuthPolicyMode,
  parseWorkspacePolicyDetail,
  type OrgAuthPolicyDetail,
  type OrgAuthPolicyMode,
} from "./WorkspaceTwoFactorPolicy";

type Translate = (english: string) => string;

type RequiredWorkspace = {
  id: string;
  name: string;
  mode?: OrgAuthPolicyMode;
  enforcementStartsAt?: string | null;
};

export type UserPasskey = {
  credentialId: string;
  label: string;
  deviceType: string | null;
  backedUp: boolean | null;
  transports: string[];
  createdAt: string;
  lastUsedAt: string | null;
};

export type AccountSecurityState = {
  email: string;
  hasPassword: boolean;
  twoFactorEnabled: boolean;
  backupCodesRemaining: number;
  requiredByWorkspaces: RequiredWorkspace[];
  passkeys: UserPasskey[];
};

export type TwoFactorSetup = { totpURI: string; backupCodes: string[] };

export type TwoFactorPanel = "none" | "enable-password" | "verify" | "regen" | "disable";

export function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function errorCodeOf(body: unknown): string | undefined {
  if (!isRecord(body)) return undefined;
  if (typeof body.code === "string") return body.code;
  const nested = body.error;
  return isRecord(nested) && typeof nested.code === "string" ? nested.code : undefined;
}

function errorMessageOf(body: unknown, fallback: string): string {
  if (isRecord(body)) {
    if (typeof body.message === "string" && body.message.trim()) return body.message;
    const nested = body.error;
    if (isRecord(nested) && typeof nested.message === "string" && nested.message.trim()) {
      return nested.message;
    }
  }
  return fallback;
}

function buildApiError(body: unknown, response: Response): ApiError {
  return new ApiError(errorMessageOf(body, `${response.status} ${response.statusText}`), response.status, {
    code: errorCodeOf(body),
  });
}

export function extractSecret(totpURI: string): string {
  try {
    return new URL(totpURI).searchParams.get("secret") ?? "";
  } catch {
    return "";
  }
}

export function downloadBackupCodes(codes: string[], heading: string): void {
  if (typeof document === "undefined" || typeof URL === "undefined" || typeof URL.createObjectURL !== "function") {
    return;
  }
  const content = `${heading}\n\n${codes.join("\n")}\n`;
  const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = "cadence-backup-codes.txt";
  link.click();
  URL.revokeObjectURL(url);
}

function parseRequiredWorkspaces(raw: unknown): RequiredWorkspace[] {
  if (!Array.isArray(raw)) return [];
  const out: RequiredWorkspace[] = [];
  for (const entry of raw) {
    if (!isRecord(entry) || typeof entry.id !== "string" || typeof entry.name !== "string") continue;
    const mode = isOrgAuthPolicyMode(entry.mode) ? entry.mode : undefined;
    const enforcementStartsAt =
      typeof entry.enforcementStartsAt === "string" || entry.enforcementStartsAt === null
        ? entry.enforcementStartsAt
        : undefined;
    out.push({
      id: entry.id,
      name: entry.name,
      ...(mode ? { mode } : {}),
      ...(enforcementStartsAt !== undefined ? { enforcementStartsAt } : {}),
    });
  }
  return out;
}

export function parsePasskeys(raw: unknown): UserPasskey[] {
  if (!Array.isArray(raw)) return [];
  const out: UserPasskey[] = [];
  for (const entry of raw) {
    if (
      !isRecord(entry) ||
      typeof entry.credentialId !== "string" ||
      !entry.credentialId ||
      typeof entry.label !== "string" ||
      typeof entry.createdAt !== "string"
    ) {
      continue;
    }
    const transports = Array.isArray(entry.transports)
      ? entry.transports.filter((item): item is string => typeof item === "string")
      : [];
    out.push({
      credentialId: entry.credentialId,
      label: entry.label,
      deviceType: typeof entry.deviceType === "string" ? entry.deviceType : null,
      backedUp: typeof entry.backedUp === "boolean" ? entry.backedUp : null,
      transports,
      createdAt: entry.createdAt,
      lastUsedAt: typeof entry.lastUsedAt === "string" ? entry.lastUsedAt : null,
    });
  }
  return out;
}

export function formatMetaDate(iso: string | null): string {
  if (!iso) return "";
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? new Date(ms).toLocaleDateString() : iso;
}

function parseSecurityState(payload: unknown): AccountSecurityState {
  if (
    !isRecord(payload) ||
    typeof payload.email !== "string" ||
    typeof payload.hasPassword !== "boolean" ||
    typeof payload.twoFactorEnabled !== "boolean" ||
    typeof payload.backupCodesRemaining !== "number"
  ) {
    throw new Error("unexpected security state");
  }
  const requiredByWorkspaces = parseRequiredWorkspaces(payload.requiredByWorkspaces);
  return {
    email: payload.email,
    hasPassword: payload.hasPassword,
    twoFactorEnabled: payload.twoFactorEnabled,
    backupCodesRemaining: payload.backupCodesRemaining,
    requiredByWorkspaces,
    passkeys: parsePasskeys(payload.passkeys),
  };
}

export function translateSecurityError(error: unknown, t: Translate, fallback: string): string {
  if (!(error instanceof ApiError)) return t(fallback);
  switch (error.code) {
    case "invalid_password":
      return t("Current password is incorrect.");
    case "password_already_set":
      return t("A password is already set for this account.");
    case "password_not_set":
      return t("Set a password before attempting to change it.");
    case "invalid_totp_code":
      return t("That verification code didn’t match. Try the latest 6-digit code.");
    case "two_factor_already_enabled":
      return t("Two-factor authentication is already enabled.");
    case "two_factor_not_enabled":
      return t("Two-factor authentication is not enabled.");
    case "two_factor_not_started":
      return t("Two-factor setup expired. Start again.");
    case "two_factor_required_by_org":
      return t("Two-factor authentication is required by workspace policy and cannot be disabled.");
    case "not_found":
      return t("That passkey was already removed.");
    case "user_passkey_unavailable":
      return t("Passkeys are unavailable on this browser or site right now.");
    case "user_passkey_invalid":
      return t("Passkey verification failed or timed out. Try again.");
    case "passkey_limit_reached":
      return t("You have reached the maximum number of passkeys.");
    case "passkey_already_registered":
      return t("That passkey is already registered to your account.");
    case "rate_limited":
      return t("Too many attempts. Please wait a moment and try again.");
    case "account_temporarily_locked":
      return t("Too many failed attempts. Please wait before trying again.");
    case "operator_unsupported":
      return t("Account security settings are personal to a signed-in user.");
    case "email_delivery_failed":
      return t("Could not send the password reset email right now. Try again later.");
    case "membership_changed":
      return t("Your access changed. Reload the page and try again.");
    case "owner_two_factor_required":
      return t("Enable and verify two-factor authentication on your own account first before enforcing it for this workspace.");
    case "owner_required":
      return t("Only workspace owners can view or change organization security policy.");
    case "version_conflict":
      return t("The workspace policy changed elsewhere. The latest state has been loaded.");
    case "validation_failed":
      return t("Check your input and try again.");
    default:
      return t(fallback);
  }
}

export async function readSecurity(signal?: AbortSignal): Promise<AccountSecurityState> {
  return withPrivateOperation(async (operation) => {
    const response = await privateFetch("/api/account/security", { headers: sessionHeaders() }, operation);
    const parsed: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) throw buildApiError(parsed, response);
    return parseSecurityState(parsed);
  }, signal);
}

export async function readWorkspacePolicy(signal?: AbortSignal): Promise<OrgAuthPolicyDetail | null> {
  return withPrivateOperation(async (operation) => {
    const response = await privateFetch(
      "/api/account/security/workspace-policy",
      { headers: sessionHeaders() },
      operation,
    );
    const parsed: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (response.status === 404 || response.status === 403) {
      return null;
    }
    if (!response.ok) throw buildApiError(parsed, response);
    return parseWorkspacePolicyDetail(parsed);
  }, signal);
}

async function mutateSecurity(method: "POST" | "PUT", path: string, body: object): Promise<unknown> {
  return withPrivateOperation(async (operation) => {
    const response = await privateFetch(
      path,
      {
        method,
        headers: {
          "Content-Type": "application/json",
          "X-Cadence-Board": "1",
          ...sessionHeaders(),
        },
        body: JSON.stringify(body),
      },
      operation,
    );
    const parsed: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) throw buildApiError(parsed, response);
    if (parsed === null) {
      throw new ApiError("The board answered without a readable receipt.", response.status);
    }
    return parsed;
  });
}

export async function putWorkspacePolicy(body: {
  mode: OrgAuthPolicyMode;
  gracePeriodDays: number;
  expectedRevision: number;
}): Promise<OrgAuthPolicyDetail> {
  return parseWorkspacePolicyDetail(
    await mutateSecurity("PUT", "/api/account/security/workspace-policy", body),
  );
}

export async function postSecurity(path: string, body: object): Promise<unknown> {
  return mutateSecurity("POST", path, body);
}
