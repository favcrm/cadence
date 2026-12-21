/**
 * Agent profile and agent knowledge staged decision parsers.
 */

import { visible } from "./reviewBlockModel";
import {
  isRecord,
  parseChange,
  parseOrigin,
  rawText,
  str,
  strList,
  type StagedWriteBase,
} from "./stagedWritePrimitives";
import type {
  AgentProfileCreateKnowledgeFile,
  AgentProfileCreateProposal,
  AgentProfileCreateSkillDraftPin,
  StagedChange,
  StagedResult,
  StagedWrite,
} from "./stagedWriteTypes";

export function parseAgentProfileCreateProposal(input: Record<string, unknown>, rowReason: string | null): AgentProfileCreateProposal | null {
  const rawAlias = str(input.alias) ?? str(input.name);
  if (rawAlias === null) return null;
  const alias = visible(rawAlias.trim().replace(/^@+/, "")) || visible(rawAlias.trim());
  const rawName = str(input.name);
  const name = rawName ? visible(rawName.trim()) : null;
  const rawCatalogue = str(input.catalogue);
  const catalogue = rawCatalogue ? visible(rawCatalogue.trim()) : null;
  const rawRole = str(input.role) ?? str(input.team_role);
  const role = rawRole ? visible(rawRole.trim()) : null;
  const rawProject = str(input.default_project);
  const defaultProject = rawProject ? visible(rawProject.trim()) : null;
  const allowedApps = strList(input.allowed_apps);
  const allowedCallers = strList(input.allowed_callers);
  const skills = strList(input.skills);
  const enabledTools = strList(input.enabled_tools);
  const appLinks: string[] = [];
  if (Array.isArray(input.app_links)) {
    for (const item of input.app_links) {
      if (typeof item === "string") {
        const s = str(item);
        if (s) appLinks.push(visible(s.trim()));
      } else if (isRecord(item)) {
        const key = str(item.app_key) ?? str(item.app) ?? str(item.key) ?? str(item.name);
        const access = str(item.access);
        if (key) appLinks.push(visible(access ? `${key.trim()} (${access.trim()})` : key.trim()));
      }
    }
  }
  const approveSkillDrafts: AgentProfileCreateSkillDraftPin[] = [];
  if (Array.isArray(input.approve_skill_drafts)) {
    for (const item of input.approve_skill_drafts) {
      if (typeof item === "string") {
        const s = str(item);
        if (s) approveSkillDrafts.push({ name: visible(s.trim()), revision: null, digest: null });
      } else if (isRecord(item)) {
        const skillName = str(item.name);
        if (!skillName) continue;
        const rev = typeof item.revision === "number" && Number.isInteger(item.revision) && item.revision >= 1 ? item.revision : null;
        const digest = str(item.digest);
        approveSkillDrafts.push({
          name: visible(skillName.trim()),
          revision: rev,
          digest: digest ? visible(digest.trim()) : null,
        });
      }
    }
  }
  const knowledgeFiles: AgentProfileCreateKnowledgeFile[] = [];
  if (Array.isArray(input.knowledge_files)) {
    for (const item of input.knowledge_files) {
      if (typeof item === "string") {
        const s = str(item);
        if (s) knowledgeFiles.push({ path: visible(s.trim()), summary: null });
      } else if (isRecord(item)) {
        const path = str(item.filename) ?? str(item.path) ?? str(item.name) ?? str(item.title);
        if (!path) continue;
        const content = str(item.summary) ?? str(item.description);
        knowledgeFiles.push({
          path: visible(path.trim()),
          summary: content ? visible(content.trim()) : null,
        });
      }
    }
  }
  const rawResponsibilities = str(input.responsibilities) ?? str(input.job);
  const responsibilities = rawResponsibilities ? visible(rawResponsibilities) : null;
  const rawModel = str(input.model);
  const model = rawModel ? visible(rawModel.trim()) : null;
  const rawReason = rowReason ?? str(input.reason);
  const reason = rawReason ? visible(rawReason.trim()) : null;
  return {
    alias,
    name,
    catalogue,
    role,
    defaultProject,
    allowedApps,
    allowedCallers,
    skills,
    approveSkillDrafts,
    knowledgeFiles,
    enabledTools,
    appLinks,
    responsibilities,
    model,
    reason,
  };
}

export function parseAgentProfileProposeCreate(
  base: StagedWriteBase,
  row: Record<string, unknown>,
  result: StagedResult | null,
): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : null;
  if (input === null) return null;
  const proposal = parseAgentProfileCreateProposal(input, str(row.reason));
  if (proposal === null) return null;
  const complete = row.changes_complete !== false;
  let changes: StagedChange[] = [];
  if (Array.isArray(row.changes)) {
    const parsed = row.changes.map(parseChange);
    if (parsed.some((c) => c === null)) return null;
    changes = (parsed as StagedChange[]).map((c) => ({
      ...c,
      field: visible(c.field),
      label: visible(c.label),
      ...(typeof c.before === "string" ? { before: visible(c.before) } : {}),
      ...(typeof c.after === "string" ? { after: visible(c.after) } : {}),
    }));
  } else {
    const add = (field: string, label: string, after: string | null | undefined) => {
      if (after !== undefined && after !== null && after !== "") {
        changes.push({ field, label, kind: "added", after });
      }
    };
    add("alias", "Alias", `@${proposal.alias}`);
    add("name", "Name", proposal.name);
    add("catalogue", "Catalogue", proposal.catalogue ?? "custom");
    add("default_project", "Default project", proposal.defaultProject);
    if (proposal.allowedApps.length > 0) add("allowed_apps", "Allowed apps", proposal.allowedApps.join(", "));
    if (proposal.appLinks.length > 0) add("app_links", "App links", proposal.appLinks.join(", "));
    if (proposal.allowedCallers.length > 0) add("allowed_callers", "Allowed callers", proposal.allowedCallers.join(", "));
    if (proposal.knowledgeFiles.length > 0) {
      add("knowledge_files", "Knowledge files", proposal.knowledgeFiles.map((f) => f.path).join(", "));
    }
    if (proposal.skills.length > 0) add("skills", "Skills", proposal.skills.join(", "));
    if (proposal.enabledTools.length > 0) add("enabled_tools", "Enabled opt-in tools", proposal.enabledTools.join(", "));
    add("responsibilities", "Instructions", proposal.responsibilities);
  }
  const origin = parseOrigin(row.origin);
  const defaultTitle =
    proposal.name && proposal.name.toLowerCase() !== proposal.alias.toLowerCase()
      ? `Create agent: ${proposal.name} (@${proposal.alias})`
      : `Create agent: @${proposal.alias}`;
  return {
    ...base,
    kind: "agent_profile_propose_create",
    title: visible(str(row.title) ?? defaultTitle),
    app: "Agents",
    target: { kind: "agent_profile", label: `@${proposal.alias}`, id: null },
    changes,
    unchangedCount: 0,
    changesComplete: complete,
    reason: proposal.reason,
    consent: null,
    effects: [],
    raw: visible(rawText(input)),
    origin: origin === null ? null : { ...origin, label: visible(origin.label), via: visible(origin.via) },
    result,
    recordLink: null,
    connected: null,
    customMcp: null,
    agentProfileCreate: proposal,
  };
}

/** AOS-906: owner-staged CAS Markdown knowledge write for an active agent profile. */
export function parseAgentKnowledgeProposeWrite(
  base: StagedWriteBase,
  row: Record<string, unknown>,
  result: StagedResult | null,
): StagedWrite | null {
  const input = isRecord(row.input) ? row.input : null;
  if (input === null) return null;
  const profileId = str(input.profile_id);
  const filename = str(input.filename);
  if (profileId === null || filename === null) return null;
  const profileName = str(input.profile_name) ?? profileId;
  const complete = row.changes_complete === true;
  let changes: StagedChange[] = [];
  if (complete) {
    if (!Array.isArray(row.changes)) return null;
    const parsed = row.changes.map(parseChange);
    if (parsed.some((c) => c === null)) return null;
    changes = (parsed as StagedChange[]).map((c) => ({
      ...c,
      field: visible(c.field),
      label: visible(c.label),
      ...(typeof c.before === "string" ? { before: visible(c.before) } : {}),
      ...(typeof c.after === "string" ? { after: visible(c.after) } : {}),
    }));
  }
  const rawReason = str(row.reason) ?? str(input.reason);
  const origin = parseOrigin(row.origin);
  return {
    ...base,
    proposer: base.proposer ? { ...base.proposer, label: visible(base.proposer.label) } : null,
    kind: "agent_knowledge_propose_write",
    title: visible(str(row.title) ?? `Update knowledge: @${profileName}/${filename}`),
    app: "Agents",
    target: {
      kind: "agent_knowledge",
      label: visible(`@${profileName}/${filename}`),
      id: visible(profileId),
    },
    changes,
    unchangedCount: 0,
    changesComplete: complete,
    reason: rawReason === null ? null : visible(rawReason),
    consent: null,
    effects: [],
    raw: visible(rawText(input)),
    origin: origin === null ? null : { ...origin, label: visible(origin.label), via: visible(origin.via) },
    result: result?.code === undefined ? result : { ...result, code: visible(result.code) },
    recordLink: null,
    connected: null,
    customMcp: null,
  };
}
