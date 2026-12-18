import type * as Api from "../generated/board-api";

/**
 * `POST /api/agents` body. `location` is the only setup choice: `cloud`
 * sends no provider or endpoint kind (the daemon sets `sandbox`/`sandbox`);
 * `local` sends the existing provider and endpoint kind plus cwd. No
 * per-issue location exists.
 */
export interface AgentRegisterBody {
  alias: string;
  location?: "local" | "cloud";
  provider?: string;
  endpoint_kind?: string;
  role?: string;
  team_role?: string;
  model_policy?: string;
  cwd?: string;
  sandbox?: string;
  instructions?: string;
  params?: string;
}

/** CAD-1989: `POST /api/agent-profiles` body, generated from the Rust type. */
export type AgentProfileBody = Api.AgentProfileReq;

/** Recommended Cadence App pairing declared by an admin-managed specialist role. */
export interface RoleRecommendedApp {
  app_key: string;
  access: "read" | "draft";
  default_bind: boolean;
}

/** One role of `GET /api/agent-roles`. Roles carry no model. */
export interface AgentRole {
  id: string;
  category: string;
  title: string;
  look: string;
  team_role: string;
  kind: "tickets" | "apps";
  job: string;
  does: string[];
  skills: string[];
  tools: string[];
  first_tasks: string[];
  /** The text a hire stores as the agent's instructions. */
  instructions: string;
  /** Optional DB-backed specialist metadata (AOS-800 / CAD-2857). */
  recommended_apps?: RoleRecommendedApp[];
  disabled_tools?: string[];
  context_seed?: string | null;
}

export interface AgentRolesPayload {
  categories: { id: string; label: string }[];
  roles: AgentRole[];
  install: { hosted: boolean; provider: string; endpoint_kind: string };
}

/** `POST /api/agents/<alias>/instructions` reply. `applies` says when the
 *  agent sees the new text. */
export interface InstructionsResult {
  alias: string;
  state: string;
  applies: "next_turn" | "next_launch" | "not_delivered";
  briefing?: string | { error: string };
  old_sha256?: string | null;
  new_sha256?: string;
}

/** `GET|POST /api/agent-profiles/<id>` on a hosted board: the stored profile
 *  with the `revision` its writes are fenced on. Typed here because the board
 *  API generator covers the roster row, which carries neither. */
export interface StoredAgentProfile {
  id: string;
  name: string;
  role: string;
  responsibilities: string;
  skills: string[];
  status: "active" | "archived";
  revision: number;
  created_at: number;
  updated_at: number;
  created_by: string;
  catalogue: string | null;
  model: string;
  /** AOS-495: tool groups switched off. Absent means none are. */
  disabled_tools?: string[];
  /** AOS-679: opt-in tool groups switched on. Absent means none are. */
  enabled_tools?: string[];
  /** AOS-800: optional app allowlist (`null` = unrestricted). */
  allowed_apps?: string[] | null;
}

/** `GET /api/workspace-skills` on a hosted board (agenticos-v2 AOS-626): one
 *  skill of the workspace library. `latest_revision` may be a draft. */
export interface WorkspaceSkillSummary {
  name: string;
  latest_revision: number;
  latest_digest: string;
  description: string;
  /** Null until an owner approves a revision, and again after a revoke. */
  approved: { revision: number; digest: string; by: string; at: number } | null;
  created_by: string;
  created_at: number;
  updated_at: number;
  /** CAD-2429: the agents whose profile lists this skill. A board that
   *  predates it omits the field (agenticos-v2 #2193); absent is unknown, never none. */
  used_by?: WorkspaceSkillUser[];
  /** CAD-3113 / AOS-921: look-only verification state pinned to revision + digest. */
  last_dry_run_status?: "passed" | "failed" | null;
  last_dry_run_revision?: number | null;
  last_dry_run_digest?: string | null;
  last_dry_run_at?: number | null;
}

export interface WorkspaceSkillDryRunResult {
  skill: WorkspaceSkillSummary;
  dry_run?: {
    status: "passed" | "failed";
    revision: number;
    digest: string;
    at: number;
    summary?: string;
    blocked_outbound_channels?: string[];
    findings?: Array<{ severity: string; code: string; file: string; detail: string }>;
  };
}

export interface WorkspaceSkillUser {
  profile_id: string;
  name: string;
  status: "active" | "archived";
}

/** `GET /api/workspace-skills/<name>[?revision=N]`: one revision, its files as text. */
export interface WorkspaceSkillRead {
  notice: string;
  skill: WorkspaceSkillSummary;
  revision: {
    name: string;
    revision: number;
    digest: string;
    description: string;
    files: Record<string, string>;
    created_by: string;
    author: string | null;
    created_at: number;
  };
  /** Whether the revision shown is the approved one. */
  approved: boolean;
}

/** `POST /api/workspace-skills/<name>/draft`: saved draft revision and updated summary. */
export interface WorkspaceSkillDraftResult {
  skill: WorkspaceSkillSummary;
  revision: WorkspaceSkillRead["revision"];
  created: boolean;
}

/** CAD-1548 Settings > Agents. Field names match the approved draft document. */
export type AgentScope = "off" | "allow" | "master" | "worker";
export type AgentProviderKind = "Pi extension" | "native CLI";

export interface AgentHarness {
  id: string;
  label: string;
  cli: string;
  note: string;
}

export interface AgentProvider {
  id: string;
  label: string;
  kind: AgentProviderKind;
  pin: string;
  gate: boolean;
  paid: boolean;
  note: string;
}

export interface AgentModel {
  id: string;
  provider: string;
  ctx: string;
  out: string;
  thinking: boolean | null;
  images: boolean | null;
}

export interface AgentProfile {
  id: string;
  role: string;
  model: string;
  job: string;
}

export interface AgentPin {
  pkg: string;
  pinned: string;
}

export interface AgentSettingsConfig {
  harnesses: AgentHarness[];
  providers: AgentProvider[];
  models: AgentModel[];
  profiles: AgentProfile[];
  scope: Record<string, AgentScope>;
  roleDefaults: Record<string, string>;
  pins: AgentPin[];
}

export interface AgentHarnessObservation {
  installed: boolean | null;
  version: string | null;
  live: number;
}

export interface AgentProfileFile {
  path: string;
  status: "not written" | "in sync" | "needs sync" | "unmanaged";
}

export interface AgentProfileObservation {
  version: string;
  usedBy: string[];
  history: Array<{ at: string; what: string }>;
  files: AgentProfileFile[];
}

export interface AgentSettingsObservations {
  harnesses: Record<string, AgentHarnessObservation>;
  models: Record<string, { live: number }>;
  profiles: Record<string, AgentProfileObservation>;
}

export interface AgentCatalogModel {
  id: string;
  ctx: string;
  out: string;
  thinking: boolean | null;
  images: boolean | null;
}

export interface AgentCatalog {
  source: string;
  fetchedAt: string;
  models: AgentCatalogModel[];
  error?: string;
}

export interface AgentSettingsSnapshot {
  revision: string;
  read_only: boolean;
  config: AgentSettingsConfig;
  observations: AgentSettingsObservations;
  catalogs: Record<string, AgentCatalog>;
}

export interface AgentSyncResult {
  snapshot: AgentSettingsSnapshot;
  files: Array<{ profile: string; path: string; status: string }>;
}

export interface AgentPreviewResult {
  command: string | null;
  model: string | null;
  source: string;
  allowed: boolean;
  reasons: string[];
  profile_revision: string;
}
