import { useEffect, useState } from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import type {
  NativeSkillItem,
  NativeToolItem,
} from "../../lib/types";
import { MASTER } from "../home/master";
import {
  BUNDLED_SKILLS,
  type AgentTab,
} from "./agentTabModel";
import RoutinesTab from "./RoutinesTab";
import Switch from "../../ui/Switch";
import { refusal } from "./workspaceSkills";
import { OPT_IN_TOOL_GROUPS, toolGroupOn, withEnabledGroup } from "./profileTools";
import {
  GUARD_POLICY_ROWS,
  GUARD_TIER_LABELS,
  applyGuardTier,
  resolveGuardTier,
  type GuardRowId,
  type GuardTier,
} from "./guardPolicyMatrix";
import {
  Facts,
  ItemDrawer,
  ManageRow,
  Note,
  RoleRead,
  Rows,
  type TabContext,
} from "./agentTabPrimitives";
import { History, Instructions } from "./AgentWorkTabs";
import { WorkspaceSkills } from "./WorkspaceSkillsSection";

export type { TabContext } from "./agentTabPrimitives";
export { FirstJobs, Work } from "./AgentWorkTabs";
export { WorkspaceSkills } from "./WorkspaceSkillsSection";
export { AgentSettingsDrawer } from "./AgentSettingsDrawer";

function NativeToggle({
  name,
  required,
  enabled,
  canToggle,
  pending,
  onToggle,
}: {
  name: string;
  required: boolean;
  enabled: boolean;
  canToggle: boolean;
  pending: boolean;
  onToggle: () => void;
}) {
  const t = useTranslate();
  return (
    <span className="sk-switch" data-state={enabled ? "on" : "off"}>
      {required ? (
        <>
          {t("Required")}
          <Switch checked={true} disabled label={`${t("On for this agent")}: ${name}`} onToggle={() => {}} />
        </>
      ) : canToggle ? (
        <>
          {t(enabled ? "On" : "Off")}
          <Switch checked={enabled} pending={pending} label={`${t("On for this agent")}: ${name}`} onToggle={onToggle} />
        </>
      ) : (
        t(enabled ? "On" : "Off")
      )}
    </span>
  );
}

function loadedLabel(loaded: boolean | null | undefined): string {
  if (loaded === true) return "Loaded in current session";
  if (loaded === false) return "Not loaded in running session";
  return "Not recorded";
}

function Skills({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [open, setOpen] = useState<string | null>(null);
  const [saving, setSaving] = useState<string | null>(null);
  const [override, setOverride] = useState<{ alias: string; enabled: string[] } | null>(null);
  const named = c.role?.skills ?? [];
  const isMaster = c.alias === MASTER;
  // CAD-2092: when the native daemon serves `native_skills`, each bundled skill
  // carries its real per-agent enabled state, runtime-reported `loaded` evidence,
  // and the exact `SKILL.md` + files the agent sees. Older daemons / members fall
  // back to the read-only bundled list and never claim "In every session" without evidence.
  const nativeCatalog: NativeSkillItem[] | null = !c.hired && Array.isArray(c.detail?.native_skills) ? c.detail.native_skills : null;
  useEffect(() => {
    setOverride(null);
  }, [c.alias, c.detail]);

  const effectiveNative: NativeSkillItem[] | null = nativeCatalog
    ? nativeCatalog.map((item) => ({
        ...item,
        enabled: item.required || (override && override.alias === c.alias ? override.enabled.includes(item.name) : item.enabled),
      }))
    : null;

  const canToggleNative = Boolean(effectiveNative && c.writable && !isMaster);

  async function toggleNativeSkill(name: string, nextOn: boolean) {
    if (!effectiveNative || saving) return;
    const item = effectiveNative.find((s) => s.name === name);
    if (!item || item.required) return;
    const nextEnabled = effectiveNative.filter((s) => (s.name === name ? nextOn : s.enabled)).map((s) => s.name);
    setSaving(name);
    try {
      const res = await api.setAgentSkills(c.alias, nextEnabled);
      setOverride({ alias: c.alias, enabled: res.skills });
      c.retryDetail();
      c.toast("ok", t(res.applies === "immediate" ? "Saved." : "Saved. Applies next session."));
    } catch (err) {
      const why = refusal(err);
      c.toast(why.unconfirmed ? "warn" : "err", t(why.text));
    } finally {
      setSaving(null);
    }
  }

  const bundledNames = c.hired
    ? []
    : effectiveNative
      ? effectiveNative.map((s) => s.name)
      : BUNDLED_SKILLS.map((skill) => skill.name as string);
  const extraRoleNames = named.filter((name) => !bundledNames.includes(name));
  const line = (name: string) =>
    effectiveNative?.find((s) => s.name === name)?.line ??
    BUNDLED_SKILLS.find((skill) => skill.name === name)?.line ??
    "Named by its role";
  // CAD-2419: a hosted profile also has the workspace's own skill library.
  const workspace = c.hired !== undefined && c.doc.kind === "hosted";
  const none = bundledNames.length === 0 && extraRoleNames.length === 0 && c.roleRead === "read" ? <Note>{t("No skills are recorded for this agent.")}</Note> : null;
  if (none && !workspace) return none;

  const openNative = open && effectiveNative ? effectiveNative.find((s) => s.name === open) ?? null : null;

  return (
    <div className="ap-body">
      {effectiveNative && effectiveNative.length > 0 ? (
        <div className="sk-list" data-work-panel="native-skills">
          {effectiveNative.map((skill) => (
            <div key={skill.name} className="sk-card">
              <button type="button" className="sk-open" data-record-id={`skill-${skill.name}`} onClick={() => setOpen(skill.name)}>
                <span className="sk-title">
                  <b>{skill.name}</b>
                  {skill.enabled && skill.loaded === false && (
                    <span className="chip bg-warn/10 text-warn">{t("Not loaded")}</span>
                  )}
                </span>
                <span className="sk-desc">{t(skill.line)}</span>
              </button>
              <NativeToggle
                name={skill.name}
                required={skill.required}
                enabled={skill.enabled}
                canToggle={canToggleNative}
                pending={saving !== null}
                onToggle={() => void toggleNativeSkill(skill.name, !skill.enabled)}
              />
            </div>
          ))}
        </div>
      ) : (
        bundledNames.length > 0 && (
          <Rows>
            {bundledNames.map((name) => (
              <ManageRow key={name} id={`skill-${name}`} name={name} line={t(line(name))} onOpen={() => setOpen(name)} />
            ))}
          </Rows>
        )
      )}
      {extraRoleNames.length > 0 && (
        <Rows>
          {extraRoleNames.map((name) => (
            <ManageRow key={name} id={`skill-${name}`} name={name} line={t(line(name))} onOpen={() => setOpen(name)} />
          ))}
        </Rows>
      )}
      <RoleRead c={c} />
      {workspace && <WorkspaceSkills doc={c.doc} writable={c.writable} toast={c.toast} absent={none} scopedRoster={c.scopedRoster} />}
      {open && (
        <ItemDrawer title={open} onClose={() => setOpen(null)}>
          <p className="ap-drawer-lead">{t(line(open))}</p>
          <Facts
            items={[
              ["Source", t(bundledNames.includes(open) ? "Bundled" : "Role")],
              [
                "Policy",
                openNative
                  ? t(
                      openNative.required
                        ? "Required — cannot be turned off or deleted"
                        : "Bundled — can be turned off, not deleted",
                    )
                  : null,
              ],
              // CAD-2092: loaded state comes only from runtime evidence, never installed bytes.
              ["Loaded", t(loadedLabel(openNative?.loaded))],
              ["Applies", openNative && !openNative.required ? t("Next session") : null],
              ["Named by its role", c.role ? t(named.includes(open) ? "Yes" : "No") : null],
            ]}
          />
          {openNative?.skill_md && (
            <section className="sk-sec">
              <h4>SKILL.md</h4>
              <pre className="sk-pre">{openNative.skill_md}</pre>
            </section>
          )}
          {openNative && openNative.files.length > 0 && (
            <section className="sk-sec">
              <h4>{t("Files")}</h4>
              <ul className="sk-files">
                {openNative.files.map((file) => (
                  <li key={file} className="mono">{file}</li>
                ))}
              </ul>
            </section>
          )}
        </ItemDrawer>
      )}
    </div>
  );
}

/** CAD-3109: Plain-English 3-tier `@guard` policy matrix (Allow / Ask first / Never)
 *  translating real `enabled_tools` / `disabled_tools` server authority into clear
 *  business capability rows without client-only flags. */
export function GuardPolicyMatrix({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [saving, setSaving] = useState<GuardRowId | null>(null);
  const [refusalNotice, setRefusalNotice] = useState<string | null>(null);
  if (c.doc.kind !== "hosted" && c.doc.kind !== "personal") return null;
  if (c.doc.read !== "ready") return null;
  const isPersonal = c.doc.kind === "personal";
  let toolState: { disabled_tools?: string[]; enabled_tools?: string[] };
  if (isPersonal) {
    toolState = { disabled_tools: [], enabled_tools: c.doc.personalEnabledTools ?? [] };
  } else {
    if (!c.doc.profile) return null;
    toolState = c.doc.profile;
  }

  async function selectTier(rowId: GuardRowId, nextTier: GuardTier) {
    if (saving) return;
    const currentTier = resolveGuardTier(toolState, rowId);
    if (currentTier === nextTier) {
      setRefusalNotice(null);
      return;
    }
    const outcome = applyGuardTier(toolState, rowId, nextTier);
    if (!outcome.ok) {
      setRefusalNotice(outcome.reason);
      return;
    }
    setRefusalNotice(null);
    setSaving(rowId);
    const out = await c.doc.saveEnabledTools(outcome.enabledTools);
    setSaving(null);
    if (out.kind === "saved") c.toast("ok", `${t("Saved.")} ${t("It applies when a session next loads this profile.")}`);
    else if (out.kind === "conflict") c.toast("warn", t("Someone else changed this agent, so nothing was saved. Reload to see the current tools."));
    else if (out.kind === "unconfirmed") c.toast("warn", t("Not confirmed: the connection dropped. Reload to see what the board holds."));
    else if (out.kind === "busy") c.toast("warn", t("Another save is still running. Try again in a moment."));
    else if (out.kind === "refused") c.toast("err", t(out.message));
  }

  return (
    <section className="gm-section" data-work-panel="guard-policy-matrix">
      <div className="ap-panel-h">
        <h3>{t("@guard policy rules")}</h3>
        <span className="text-micro text-ink-400">
          {t("Server-enforced permissions")}
        </span>
      </div>
      {refusalNotice && (
        <div className="gm-refusal" role="status">
          {t(refusalNotice)}
        </div>
      )}
      <div className="gm-list">
        {GUARD_POLICY_ROWS.map((row) => {
          const activeTier = resolveGuardTier(toolState, row.id);
          const ownerOnlyLocked = isPersonal && !c.operator && !row.memberSafe;
          const rowCanToggle = isPersonal
            ? c.writable && (c.operator || row.memberSafe)
            : c.writable;
          return (
            <div key={row.id} className="gm-row" data-guard-row={row.id}>
              <div className="gm-body">
                <span className="sk-title">
                  <b>{t(row.label)}</b>
                  {row.lockedFloor && (
                    <span className="gm-floor-chip">{t(row.lockedFloor)}</span>
                  )}
                  {ownerOnlyLocked && (
                    <span className="sk-owner-chip">{t("Workspace owner only")}</span>
                  )}
                </span>
                <span className="sk-desc">{t(row.description)}</span>
              </div>
              <div className="gm-seg" role="group" aria-label={t(row.label)}>
                {(["allow", "ask", "never"] as const).map((tier) => {
                  const selected = activeTier === tier;
                  const tierAllowed = row.allowedTiers.includes(tier);
                  const toneClass = selected ? ` is-${tier}` : "";
                  const lockClass = !tierAllowed ? " is-locked" : "";
                  return (
                    <button
                      key={tier}
                      type="button"
                      className={`gm-seg-btn${toneClass}${lockClass}`}
                      aria-pressed={selected}
                      aria-disabled={!tierAllowed || !rowCanToggle || saving !== null}
                      disabled={!rowCanToggle || saving !== null}
                      onClick={() => void selectTier(row.id, tier)}
                    >
                      {t(GUARD_TIER_LABELS[tier])}
                    </button>
                  );
                })}
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

/** AOS-679: opt-in tool groups on a hosted or personal profile. State is `enabled_tools`;
 *  only the owner (`writable` for hosted, `operator && writable` for personal) can change it, everyone else reads it. */
export function OptInTools({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [saving, setSaving] = useState<string | null>(null);
  if (c.doc.kind !== "hosted" && c.doc.kind !== "personal") return null;
  if (c.doc.read === "unsupported") return <Note>{t("Your assistant’s tools are not configured here yet.")}</Note>;
  if (c.doc.read === "reading") return <Note>{t("Loading tools…")}</Note>;
  if (c.doc.read === "failed") return <Note>{t("These tools couldn’t be read.")}</Note>;
  const isPersonal = c.doc.kind === "personal";
  const profile = c.doc.read === "ready" ? c.doc.profile : null;
  if (!isPersonal && !profile) return null;
  if (c.doc.read !== "ready") return null;
  const toolState = isPersonal
    ? { disabled_tools: [], enabled_tools: c.doc.personalEnabledTools ?? [] }
    : profile!;
  const enabledCount = OPT_IN_TOOL_GROUPS.filter((g) => toolGroupOn(toolState, g.id)).length;

  async function toggle(group: string, on: boolean) {
    if (saving) return;
    setSaving(group);
    const out = await c.doc.saveEnabledTools(withEnabledGroup(toolState, group, on));
    setSaving(null);
    if (out.kind === "saved") c.toast("ok", `${t("Saved.")} ${t("It applies when a session next loads this profile.")}`);
    else if (out.kind === "conflict") c.toast("warn", t("Someone else changed this agent, so nothing was saved. Reload to see the current tools."));
    else if (out.kind === "unconfirmed") c.toast("warn", t("Not confirmed: the connection dropped. Reload to see what the board holds."));
    else if (out.kind === "busy") c.toast("warn", t("Another save is still running. Try again in a moment."));
    else if (out.kind === "refused") c.toast("err", t(out.message));
  }

  return (
    <section className="sk-optin-section" data-work-panel="opt-in-tools">
      <div className="ap-panel-h">
        <h3>{t("Opt-in tools")}</h3>
        <span className="text-micro text-ink-400 num">
          {t("{on} / {total} enabled")
            .replace("{on}", String(enabledCount))
            .replace("{total}", String(OPT_IN_TOOL_GROUPS.length))}
        </span>
      </div>
      <div className="sk-list">
        {OPT_IN_TOOL_GROUPS.map((group) => {
          const on = toolGroupOn(toolState, group.id);
          const groupCanToggle = isPersonal
            ? c.writable && (c.operator || group.memberSafe)
            : c.writable;
          const ownerOnlyLocked = isPersonal && !c.operator && !group.memberSafe;
          return (
            <div key={group.id} className="sk-card">
              <div className="sk-body">
                <span className="sk-title">
                  <b>{t(group.label)}</b>
                  {ownerOnlyLocked && (
                    <span className="sk-owner-chip">{t("Workspace owner only")}</span>
                  )}
                </span>
                <span className="sk-desc">{t(group.text)}</span>
              </div>
              <NativeToggle
                name={group.label}
                required={false}
                enabled={on}
                canToggle={groupCanToggle}
                pending={saving !== null}
                onToggle={() => void toggle(group.id, !on)}
              />
            </div>
          );
        })}
      </div>
    </section>
  );
}

function Tools({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [open, setOpen] = useState<string | null>(null);
  const [saving, setSaving] = useState<string | null>(null);
  const [override, setOverride] = useState<{ alias: string; disabled: string[] } | null>(null);
  const BUILT_IN = "cadence";
  const isMaster = c.alias === MASTER;
  const nativeCatalog: NativeToolItem[] | null = !c.hired && Array.isArray(c.detail?.native_tools) ? c.detail.native_tools : null;
  useEffect(() => {
    setOverride(null);
  }, [c.alias, c.detail]);

  const effectiveNative: NativeToolItem[] | null = nativeCatalog
    ? nativeCatalog.map((tool) => ({
        ...tool,
        enabled: tool.required || (override && override.alias === c.alias ? !override.disabled.includes(tool.name) : tool.enabled),
      }))
    : null;

  const canToggleNative = Boolean(effectiveNative && c.writable && !isMaster);

  async function toggleNativeTool(name: string, nextOn: boolean) {
    if (!effectiveNative || saving) return;
    const item = effectiveNative.find((tool) => tool.name === name);
    if (!item || item.required) return;
    const nextDisabled = effectiveNative
      .filter((tool) => !tool.required && !(tool.name === name ? nextOn : tool.enabled))
      .map((tool) => tool.name);
    setSaving(name);
    try {
      const res = await api.setAgentTools(c.alias, nextDisabled);
      setOverride({ alias: c.alias, disabled: res.disabled_tools });
      c.retryDetail();
      c.toast("ok", t(res.applies === "immediate" ? "Saved." : "Saved. Applies next session."));
    } catch (err) {
      const why = refusal(err);
      c.toast(why.unconfirmed ? "warn" : "err", t(why.text));
    } finally {
      setSaving(null);
    }
  }

  const nativeNames = effectiveNative ? effectiveNative.map((tool) => tool.name) : [BUILT_IN];
  const roleTools = (c.role?.tools ?? []).filter((name) => !nativeNames.includes(name));
  const line = (name: string) =>
    effectiveNative?.find((tool) => tool.name === name)?.line ??
    (name === BUILT_IN ? "Tickets, threads and reports" : "Named by its role, not connected");
  const openNative = open && effectiveNative ? effectiveNative.find((tool) => tool.name === open) ?? null : null;

  return (
    <div className="ap-body">
      {effectiveNative && effectiveNative.length > 0 ? (
        <div className="sk-list" data-work-panel="native-tools">
          {effectiveNative.map((tool) => (
            <div key={tool.name} className="sk-card">
              <button type="button" className="sk-open" data-record-id={`tool-${tool.name}`} onClick={() => setOpen(tool.name)}>
                <span className="sk-title">
                  <b>{tool.name}</b>
                </span>
                <span className="sk-desc">{t(tool.line)}</span>
              </button>
              <NativeToggle
                name={tool.name}
                required={tool.required}
                enabled={tool.enabled}
                canToggle={canToggleNative}
                pending={saving !== null}
                onToggle={() => void toggleNativeTool(tool.name, !tool.enabled)}
              />
            </div>
          ))}
        </div>
      ) : (
        <Rows>
          <ManageRow id={`tool-${BUILT_IN}`} name={BUILT_IN} line={t(line(BUILT_IN))} onOpen={() => setOpen(BUILT_IN)} />
        </Rows>
      )}
      {roleTools.length > 0 && (
        <Rows>
          {roleTools.map((name) => (
            <ManageRow key={name} id={`tool-${name}`} name={name} line={t(line(name))} onOpen={() => setOpen(name)} />
          ))}
        </Rows>
      )}
      <RoleRead c={c} />
      <GuardPolicyMatrix c={c} />
      <OptInTools c={c} />
      {open && (
        <ItemDrawer title={open} onClose={() => setOpen(null)}>
          <p className="ap-drawer-lead">{t(openNative ? openNative.description : line(open))}</p>
          <Facts
            items={[
              ["Source", t(openNative || open === BUILT_IN ? "Built in" : "Role")],
              [
                "Policy",
                openNative
                  ? t(
                      openNative.required
                        ? "Required — cannot be turned off or deleted"
                        : "Built-in — can be turned off, not deleted",
                    )
                  : null,
              ],
              ["Applies", openNative && !openNative.required ? t("Next session") : null],
            ]}
          />
        </ItemDrawer>
      )}
    </div>
  );
}

export default function AgentTabBody({ tab, c }: { tab: AgentTab; c: TabContext }) {
  switch (tab) {
    case "routines":
      return <RoutinesTab c={c} />;
    case "history":
      return <History c={c} />;
    case "skills":
      return <Skills c={c} />;
    case "tools":
      return <Tools c={c} />;
    default:
      return <Instructions c={c} />;
  }
}
