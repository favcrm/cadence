import { ApiError } from "../../lib/api";
import type { PlatformToolRequest } from "./workspaceAppsTypes";

/** CAD-1365: the original's byte bound and the parent fetch lifetime (the metadata timeout is unchanged). */
export const ORIGINAL_MEDIA_BYTES_MAX = 10 * 1024 * 1024;
export const ORIGINAL_MEDIA_TIMEOUT_MS = 60_000;
export const ORIGINAL_MIME = ["image/png", "image/jpeg", "image/webp"];

export function appResponseError(response: Response, value: unknown): ApiError {
  const body = value as { code?: unknown; error?: string | { code?: unknown; message?: unknown } } | null;
  const nested = typeof body?.error === "object" ? body.error : null;
  const code = typeof body?.code === "string" ? body.code : typeof nested?.code === "string" ? nested.code : undefined;
  const message = typeof body?.error === "string" ? body.error : typeof nested?.message === "string" ? nested.message : `${response.status} ${response.statusText}`;
  return new ApiError(message, response.status, code ? { code } : undefined);
}

export function platformToolRequest(value: unknown, installId: string): PlatformToolRequest {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new ApiError("Invalid tool access request", 502);
  const row = value as Record<string, unknown>;
  if (typeof row.id !== "string" || !/^atr_[0-9a-f]{32}$/.test(row.id) ||
    row.install_id !== installId || typeof row.slot !== "string" || !row.slot ||
    typeof row.bundle_digest !== "string" || typeof row.tool_slug !== "string" || !row.tool_slug ||
    !["pending", "approved", "denied", "stale"].includes(String(row.state)) ||
    typeof row.management_url !== "string") throw new ApiError("Invalid tool access request", 502);
  return row as unknown as PlatformToolRequest;
}

export type AppAgentSelection = {
  digest: string;
  revision: number;
  stale: boolean;
  agent: { id: string; name: string } | null;
};

export function appAgentSelection(value: unknown, installId: string, stale: boolean): AppAgentSelection {
  const invalid = new ApiError("The server returned an invalid app agent selection", 502);
  if (typeof value !== "object" || value === null || !("install_id" in value) || value.install_id !== installId ||
    !("digest" in value) || typeof value.digest !== "string" || !/^sha256:[0-9a-f]{64}$/.test(value.digest) ||
    !("revision" in value) || typeof value.revision !== "number" || !Number.isSafeInteger(value.revision) || value.revision < 0 ||
    !("agent" in value)) throw invalid;
  const { digest, revision, agent } = value;
  if (agent === null) return { digest, revision, stale, agent };
  if (stale || revision === 0 || typeof agent !== "object" || !("profile_id" in agent) ||
    typeof agent.profile_id !== "string" || !agent.profile_id || !("profile_revision" in agent) ||
    typeof agent.profile_revision !== "number" || !Number.isSafeInteger(agent.profile_revision) || agent.profile_revision < 1 ||
    !("profile" in agent) || typeof agent.profile !== "object" || agent.profile === null ||
    !("id" in agent.profile) || agent.profile.id !== agent.profile_id ||
    !("name" in agent.profile) || typeof agent.profile.name !== "string" || !agent.profile.name.trim() ||
    !("revision" in agent.profile) || agent.profile.revision !== agent.profile_revision ||
    !("status" in agent.profile) || agent.profile.status !== "active") throw invalid;
  return { digest, revision, stale, agent: { id: agent.profile_id, name: agent.profile.name } };
}

export interface AppAutonomyPolicy {
  state?: string;
  app: string;
  read_only: boolean;
  tier1_auto_apply: boolean;
  global_read_only: boolean;
  effective_read_only: boolean;
  effective_tier1_auto_apply: boolean;
  revision: number;
  updated_by: string | null;
  updated_at: string | null;
}

export function appAutonomyPolicy(value: unknown): AppAutonomyPolicy {
  const invalid = new ApiError("The server returned an invalid app autonomy policy", 502);
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw invalid;
  const row = value as Record<string, unknown>;
  if (
    typeof row.app !== "string" ||
    typeof row.read_only !== "boolean" ||
    typeof row.tier1_auto_apply !== "boolean" ||
    typeof row.global_read_only !== "boolean" ||
    typeof row.effective_read_only !== "boolean" ||
    typeof row.effective_tier1_auto_apply !== "boolean" ||
    typeof row.revision !== "number" ||
    !Number.isSafeInteger(row.revision) ||
    row.revision < 0 ||
    (row.updated_by !== null && row.updated_by !== undefined && typeof row.updated_by !== "string") ||
    (row.updated_at !== null && row.updated_at !== undefined && typeof row.updated_at !== "string")
  ) {
    throw invalid;
  }
  return {
    ...(typeof row.state === "string" ? { state: row.state } : {}),
    app: row.app,
    read_only: row.read_only,
    tier1_auto_apply: row.tier1_auto_apply,
    global_read_only: row.global_read_only,
    effective_read_only: row.effective_read_only,
    effective_tier1_auto_apply: row.effective_tier1_auto_apply,
    revision: row.revision,
    updated_by: row.updated_by ?? null,
    updated_at: row.updated_at ?? null,
  };
}

export type AppStandingGrant = {
  id: string;
  app: string;
  app_install_id: string;
  app_digest: string;
  operation: string;
  target_table: string;
  scope: Record<string, string | number | boolean>;
  max_lines: number | null;
  max_amount_minor: number | null;
  expires_at: string;
  created_at: string;
  created_by: string;
  last_used_at: string | null;
  revoked_at: string | null;
  revoked_by: string | null;
};

export function parseStandingGrant(value: unknown): AppStandingGrant | null {
  if (typeof value !== "object" || value === null) return null;
  const g = value as Record<string, unknown>;
  if (
    typeof g.id !== "string" || !g.id ||
    typeof g.app !== "string" || !g.app ||
    typeof g.operation !== "string" || !g.operation ||
    typeof g.target_table !== "string" || !g.target_table ||
    typeof g.expires_at !== "string" ||
    typeof g.created_at !== "string"
  ) {
    return null;
  }
  const scope: Record<string, string | number | boolean> = {};
  if (typeof g.scope === "object" && g.scope !== null) {
    for (const [k, v] of Object.entries(g.scope as Record<string, unknown>)) {
      if (typeof v === "string" || typeof v === "number" || typeof v === "boolean") {
        scope[k] = v;
      }
    }
  }
  return {
    id: g.id,
    app: g.app,
    app_install_id: typeof g.app_install_id === "string" ? g.app_install_id : "",
    app_digest: typeof g.app_digest === "string" ? g.app_digest : "",
    operation: g.operation,
    target_table: g.target_table,
    scope,
    max_lines: typeof g.max_lines === "number" ? g.max_lines : null,
    max_amount_minor: typeof g.max_amount_minor === "number" ? g.max_amount_minor : null,
    expires_at: g.expires_at,
    created_at: g.created_at,
    created_by: typeof g.created_by === "string" ? g.created_by : "",
    last_used_at: typeof g.last_used_at === "string" ? g.last_used_at : null,
    revoked_at: typeof g.revoked_at === "string" ? g.revoked_at : null,
    revoked_by: typeof g.revoked_by === "string" ? g.revoked_by : null,
  };
}

export interface AgentProfileSummary {
  id: string;
  name: string;
  status: "active" | "archived";
  catalogue: string | null;
}

export function parseAgentProfileSummaries(value: unknown): AgentProfileSummary[] {
  const invalid = new ApiError("The server returned an invalid agent roster", 502);
  if (typeof value !== "object" || value === null || !("profiles" in value) || !Array.isArray(value.profiles)) {
    throw invalid;
  }
  const seen = new Set<string>();
  const rows: AgentProfileSummary[] = [];
  for (const profile of value.profiles as unknown[]) {
    if (
      typeof profile !== "object" || profile === null ||
      !("status" in profile) || (profile.status !== "active" && profile.status !== "archived") ||
      !("id" in profile) || typeof profile.id !== "string" || !profile.id ||
      !("name" in profile) || typeof profile.name !== "string" || !profile.name.trim()
    ) {
      throw invalid;
    }
    if (seen.has(profile.id)) throw invalid;
    seen.add(profile.id);
    const rawCatalogue = "catalogue" in profile ? profile.catalogue : null;
    rows.push({
      id: profile.id,
      name: profile.name,
      status: profile.status,
      catalogue: typeof rawCatalogue === "string" && rawCatalogue.trim() ? rawCatalogue : null,
    });
  }
  return rows;
}

/** One of the company's connected Instagram accounts or Facebook Pages (CAD-1290, CAD-1939). */
export interface PublishDestination { destination_id: string; label: string; toolkit: string }
