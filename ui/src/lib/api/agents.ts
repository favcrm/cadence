import { get, post } from "./http";
import type {
  InstructionsRead,
  MasterIdentityUpdate,
  MasterIdentityUpdateResult,
} from "./types";
import type {
  AgentCatalog,
  AgentPreviewResult,
  AgentProfileBody,
  AgentRegisterBody,
  AgentRolesPayload,
  AgentSettingsConfig,
  AgentSettingsSnapshot,
  AgentSkillsResult,
  AgentSyncResult,
  AgentToolsResult,
  HiredProfile,
  InstructionsResult,
  MasterCommandResult,
  MasterModels,
  MasterState,
  StoredAgentProfile,
  WorkspaceSkillDraftResult,
  WorkspaceSkillDryRunResult,
  WorkspaceSkillRead,
  WorkspaceSkillSummary,
} from "../types";

/**
 * `POST /api/agents/<alias>/resume|unfence` — the rail's agent actions
 * (CAD-574); operator-only on the board, the daemon's own rules still
 * apply (`agent_unfence` is operator-only by connection). `unfence`
 * sends the operator's reconcile `status` — the route refuses a
 * missing or unknown one.
 */
export const agentAct = (alias: string, verb: "resume" | "unfence", status?: string) =>
  post<Record<string, unknown>>(
    `/api/agents/${encodeURIComponent(alias)}/${verb}`,
    verb === "unfence" ? { status } : {},
  );

/**
 * `POST /api/agents` - create one agent row through the daemon's
 * `agent_register` (the CLI's registration path). Operator-only. Cloud
 * agents send `location: "cloud"` and the daemon pins provider and
 * endpoint kind to `sandbox`.
 */
export const registerAgent = (body: AgentRegisterBody) => post<Record<string, unknown>>("/api/agents", body);

/** `POST /api/agent-profiles` (CAD-1989) - a hire saves a profile and
 *  launches nothing. Operator only. */
export const createAgentProfile = (body: AgentProfileBody) =>
  post<{ profile: HiredProfile }>("/api/agent-profiles", body);

/** `GET /api/agent-profiles/<id>` - the stored profile and its revision. A
 *  hosted member may read an active one. */
export const agentProfile = (id: string) =>
  get<{ profile: StoredAgentProfile }>(`/api/agent-profiles/${encodeURIComponent(id)}`);

/** `POST /api/agent-profiles/<id>` - the whole profile and the revision it
 *  was read at. Owner only; a stale revision answers 409. */
export const saveAgentProfile = (id: string, body: object) =>
  post<{ profile: StoredAgentProfile }>(`/api/agent-profiles/${encodeURIComponent(id)}`, body);

/** `GET /api/workspace-skills` (CAD-2419) - the hosted workspace skill
 *  library. Any member; a board without it answers 404 or 501. */
export const workspaceSkills = () => get<{ skills: WorkspaceSkillSummary[] }>("/api/workspace-skills");

/** `GET /api/workspace-skills/<name>[?revision=N]` - one revision, the latest by default. */
export const workspaceSkill = (name: string, revision?: number) =>
  get<WorkspaceSkillRead>(
    `/api/workspace-skills/${encodeURIComponent(name)}${revision === undefined ? "" : `?revision=${revision}`}`,
  );

/** `POST /api/workspace-skills/<name>/draft` - save a new skill (expectedRevision 0) or next draft revision. */
export const draftWorkspaceSkill = (name: string, files: Record<string, string>, expectedRevision: number) =>
  post<WorkspaceSkillDraftResult>(`/api/workspace-skills/${encodeURIComponent(name)}/draft`, { files, expectedRevision });

/** `POST /api/workspace-skills/<name>/dry-run` - persist a dry-run receipt for exact revision + digest. */
export const dryRunWorkspaceSkill = (name: string, revision: number, digest: string) =>
  post<WorkspaceSkillDryRunResult>(`/api/workspace-skills/${encodeURIComponent(name)}/dry-run`, { revision, digest });

/** `POST /api/workspace-skills/<name>/approve` - owner only: exactly the revision read, by its digest. */
export const approveWorkspaceSkill = (name: string, revision: number, digest: string) =>
  post<{ skill: WorkspaceSkillSummary }>(`/api/workspace-skills/${encodeURIComponent(name)}/approve`, { revision, digest });

/** `POST /api/workspace-skills/<name>/revoke` - owner only: the approval read, by its digest. */
export const revokeWorkspaceSkill = (name: string, digest: string) =>
  post<{ skill: WorkspaceSkillSummary }>(`/api/workspace-skills/${encodeURIComponent(name)}/revoke`, { digest });

/** `POST /api/workspace-skills/<name>/delete` - owner only: an unapproved skill, at its latest revision. */
export const deleteWorkspaceSkill = (name: string, expectedRevision: number) =>
  post<{ name: string; deleted: true }>(`/api/workspace-skills/${encodeURIComponent(name)}/delete`, { expectedRevision });

/** `GET /api/agent-roles` (CAD-1752) — the role catalogue. Any signed-in viewer. */
export const agentRoles = () => get<AgentRolesPayload>("/api/agent-roles");

/** `POST /api/agents/<alias>/instructions` (CAD-1752) — replace the
 *  agent's standing instructions. Operator only. */
export const setAgentInstructions = (alias: string, instructions: string) =>
  post<InstructionsResult>(`/api/agents/${encodeURIComponent(alias)}/instructions`, { instructions });

/** `POST /api/agents/<alias>/skills` (CAD-2092) — replace the native
 *  agent's selected bundled skills. Operator only; applies next session. */
export const setAgentSkills = (alias: string, skills: string[]) =>
  post<AgentSkillsResult>(`/api/agents/${encodeURIComponent(alias)}/skills`, { skills });

/** `POST /api/agents/<alias>/tools` (CAD-2092) — replace the native
 *  agent's disabled built-in tools. Operator only; applies next session. */
export const setAgentTools = (alias: string, disabled_tools: string[]) =>
  post<AgentToolsResult>(`/api/agents/${encodeURIComponent(alias)}/tools`, { disabled_tools });

/** `GET /api/master/summary?since=` — 501 on a daemon without it. */
export const masterSummary = (since: number) =>
  get<Record<string, unknown>>(`/api/master/summary?since=${Math.floor(since)}`);

/** `GET /api/master/state` — session chips + in-flight turn (CAD-551);
 *  501 on a daemon that predates it. */
export const masterState = (conversation?: string) =>
  get<MasterState>(conversation === undefined ? "/api/master/state" : `/api/master/state?conversation=${encodeURIComponent(conversation)}`);

/** `POST /api/master/identity` (CAD-1817) — the proven operator edits
 *  the workspace coordinator's name/personality/avatar. The response is
 *  the committed identity plus when it applies; the UI never assumes a
 *  save from the request alone. */
export const masterIdentityUpdate = (body: MasterIdentityUpdate) =>
  post<MasterIdentityUpdateResult>("/api/master/identity", body);

/** CAD-2354: `POST /api/master/instructions` — the company Master's
 *  instructions, owners only (403 otherwise). */
export const masterInstructions = () => post<InstructionsRead<string>>("/api/master/instructions", {});

/** `POST /api/master/command` — an allowlisted session verb (CAD-551);
 *  operator-only, 400 `unknown_command` outside the board's set. */
export const masterCommand = (command: string, arg?: string, wait?: number, message?: string, conversation?: string) =>
  post<MasterCommandResult>(`/api/master/command${conversation ? `?conversation=${encodeURIComponent(conversation)}` : ""}`, {
    command,
    ...(arg ? { arg } : {}),
    ...(wait !== undefined ? { wait } : {}),
    ...(message !== undefined ? { message } : {}),
  });

/** `GET /api/master/models` — the dropdowns' list (CAD-575's route,
 *  operator-gated; the chip shows the refusal until it lands). */
export const masterModels = (conversation?: string) =>
  get<MasterModels>(
    `/api/master/models${conversation ? `?conversation=${encodeURIComponent(conversation)}` : ""}`,
  );

/** CAD-1548 — harnesses, profiles, providers and models. */
export const agentSettings = () => get<AgentSettingsSnapshot>("/api/settings/agents");

export const saveAgentSettings = (body: { expected_revision: string; config: AgentSettingsConfig }) =>
  post<AgentSettingsSnapshot>("/api/settings/agents", body);

export const refreshAgentCatalog = (provider: string) =>
  post<AgentCatalog>("/api/settings/agents/catalog", { provider });

export const syncAgentProfiles = (body: { expected_revision: string; profile: string | null }) =>
  post<AgentSyncResult>("/api/settings/agents/sync", body);

export const previewAgentLaunch = (body: { expected_revision: string; profile: string; harness: string }) =>
  post<AgentPreviewResult>("/api/settings/agents/preview", body);
