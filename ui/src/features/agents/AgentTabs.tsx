import { useEffect, useState } from "react";
import { api } from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { resources } from "../../lib/resources";
import { navigate } from "../../lib/useLocation";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import DrawerShell from "../app-shell/shared/DrawerShell";
import type {
  AgentAccess,
  NativeSkillItem,
  NativeToolItem,
} from "../../lib/types";
import { ProfileBlock } from "./AgentProfile";
import { MASTER } from "../home/master";
import { agentHandleProblem } from "./agentRoles";
import { profileBody } from "./instructionsDoc";
import {
  BUNDLED_SKILLS,
  type AgentTab,
} from "./agentTabModel";
import { agentLocation } from "./agentView";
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
  Failed,
  ItemDrawer,
  ManageRow,
  Note,
  Panel,
  RoleRead,
  Row,
  Rows,
  reading,
  type TabContext,
} from "./agentTabPrimitives";
import { History, Instructions } from "./AgentWorkTabs";
import { WorkspaceSkills } from "./WorkspaceSkillsSection";

export type { TabContext } from "./agentTabPrimitives";
export { FirstJobs, Work } from "./AgentWorkTabs";
export { WorkspaceSkills } from "./WorkspaceSkillsSection";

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

function ModelSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  if (c.hired) {
    return (
      <Panel title="Model">
        <Facts items={[["Model", c.hired.model === "inherit" ? t("Inherit from the runtime") : c.hired.model]]} />
      </Panel>
    );
  }
  return (
    <Panel title="Model, effort & usage">
      {c.profile ? <ProfileBlock agent={c.profile} /> : <Note>{t(c.detailFailed ? "Agent details are unavailable." : "Loading agent details…")}</Note>}
    </Panel>
  );
}

function RuntimeSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  if (c.hired) return null;
  const a = c.detail?.agent;
  const identity: [string, unknown][] = a
    ? [
        ["thread", a.thread_id],
        ["session", a.session_id],
        ["endpoint", a.endpoint],
        ["pid", a.pid],
        ["model", a.model],
        ["generation", a.generation],
        ["cwd", a.cwd],
        ["sandbox", a.sandbox],
      ]
    : [];
  const shown = (v: unknown) => v !== null && v !== undefined && v !== "";
  return (
    <Panel title="Runtime">
      {a ? (
        <dl className="rc-kv">
          <dt>{t("runtime")}</dt>
          <dd>
            {a.provider} / {a.endpoint_kind} ·{" "}
            {c.observed && agentLocation(c.observed) === "cloud"
              ? t("cloud")
              : c.hosted
                ? t("agenticos gateway")
                : t("local")}
          </dd>
          <dt>{t("home")}</dt>
          <dd>{a.cwd ?? "—"}</dd>
          <dt>{t("team role")}</dt>
          <dd>{a.team_role ?? c.observed?.team_role ?? "—"}</dd>
          <dt>{t("profile")}</dt>
          <dd>{typeof a.params?.profile === "string" ? a.params.profile : "—"}</dd>
          {identity
            .filter(([, v]) => shown(v))
            .map(([k, v]) => (
              <div key={k} className="contents">
                <dt>{k}</dt>
                <dd title={String(v)}>{String(v)}</dd>
              </div>
            ))}
          {Object.entries(a.params ?? {})
            .filter(([k]) => k !== "profile")
            .map(([k, v]) => (
              <div key={k} className="contents">
                <dt title={`param ${k}`}>{k}</dt>
                <dd title={typeof v === "string" ? v : JSON.stringify(v)}>
                  {typeof v === "string" ? v : JSON.stringify(v)}
                </dd>
              </div>
            ))}
        </dl>
      ) : c.detailNotServed ? (
        <Note>{t("This board doesn’t report runtime details.")}</Note>
      ) : c.detailFailed ? (
        <Failed text="Agent details are unavailable." onRetry={c.retryDetail} />
      ) : (
        <Note>{t("Loading agent details…")}</Note>
      )}
      {c.resume && (
        <>
          <p className="text-label text-ink-400 my-2">
            {c.observed?.resume_hint ?? t("For use in a terminal by the operator.")}
          </p>
          <pre className="ap-code">{c.resume}</pre>
        </>
      )}
    </Panel>
  );
}

function KnowledgeSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  const project = c.detail?.agent.turn_project ?? null;
  // A hosted profile's folder is keyed by its id, and the board names it. Only
  // a native agent's folder is built from its alias.
  const root = c.hired?.wiki_root ?? `agents/${c.alias}`;
  const folder = `${root}/knowledge`;
  return (
    <Panel title="Knowledge">
      <Rows>
        <Row left={t("Workspace wiki")} right="global/" />
        <Row
          left={t("Project notes of the ticket it works on")}
          right={project ? `projects/${project}/` : t("projects/<key>/ — only while on that ticket")}
        />
        <div className="ap-row">
          <span className="num min-w-0 break-words">{folder}</span>
          <Button variant="ghost" size="sm" href={`/wiki/${folder.split("/").map(encodeURIComponent).join("/")}`}>
            {t("Open")}
          </Button>
        </div>
      </Rows>
    </Panel>
  );
}

function HandleSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [draft, setDraft] = useState(c.alias);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setDraft(c.alias);
    setError(null);
  }, [c.alias]);
  if (!c.hired || !c.hostedBoard) return null;
  if (!c.writable) {
    return (
      <Panel title="Mention handle">
        <Facts items={[["Handle", `@${c.alias}`]]} />
      </Panel>
    );
  }
  const next = draft.trim();
  const dirty = next !== c.alias;
  const problem = dirty ? agentHandleProblem(next, c.otherAliases ?? []) : null;

  async function saveHandle() {
    if (!c.hired || !c.writable || saving || !dirty || problem !== null) return;
    setSaving(true);
    setError(null);
    try {
      const { profile: stored } = await api.agentProfile(c.hired.id);
      const { profile: saved } = await api.saveAgentProfile(c.hired.id, {
        ...profileBody(stored, stored.responsibilities, stored.revision),
        name: next,
      });
      await resources.agents.refresh();
      c.toast("ok", t("Handle updated"));
      c.onRenamed?.(saved.name);
    } catch (e) {
      if (e instanceof ApiError && e.status === 409 && e.code === "alias_taken") {
        setError(t("An agent with this name already exists."));
      } else if (e instanceof ApiError && e.status === 409) {
        setError(t("Someone else changed this agent, so nothing was saved. Reload to see the current handle."));
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      setSaving(false);
    }
  }

  return (
    <Panel title="Mention handle">
      <form noValidate
        className="rc-fld"
        onSubmit={(e) => {
          e.preventDefault();
          void saveHandle();
        }}
      >
        <label className="rc-fld">
          <span className="lab">{t("Handle")}</span>
          <input
            className="field num"
            value={draft}
            aria-invalid={problem !== null}
            disabled={saving}
            onChange={(e) => {
              setDraft(e.target.value);
              setError(null);
            }}
          />
        </label>
        {problem ? (
          <span className="bad" role="alert">
            {t(problem)}
          </span>
        ) : (
          <span className="hint">
            {t("How you will mention it: @{name}").replace("{name}", () => next || c.alias)}
          </span>
        )}
        {error && (
          <span className="bad" role="alert">
            {error}
          </span>
        )}
        <div className="flex items-center gap-2 pt-1">
          <Button type="submit" variant="secondary" size="sm" disabled={saving || !dirty || problem !== null}>
            {saving ? t("Saving…") : t("Save handle")}
          </Button>
        </div>
      </form>
    </Panel>
  );
}

/** The gear: everything about the agent that isn't one of its sections. */
export function AgentSettingsDrawer({ c, onClose }: { c: TabContext; onClose: () => void }) {
  const t = useTranslate();
  const body = (
    <div className="ap-body">
      <HandleSection c={c} />
      <ModelSection c={c} />
      {c.stats.some(([, value]) => value !== "—") && (
        <Panel title="Figures">
          <Facts items={c.stats.map(([label, value]) => [label, value])} />
        </Panel>
      )}
      <RuntimeSection c={c} />
      <KnowledgeSection c={c} />
      {!c.hired && <Access c={c} />}
    </div>
  );
  return (
    <DrawerShell
      kind="agent-settings"
      scrim="board"
      modal
      trapFocus
      size="md"
      label={t("Agent settings")}
      title={t("Settings")}
      subtitle={c.alias}
      onClose={onClose}
    >
      {body}
    </DrawerShell>
  );
}

/**
 * CAD-1085: durable Capabilities, Connections and Access & security on the
 * agent page. Every fact is read from the daemon (grants and connection
 * metadata) or the already-loaded agent detail; custody facts are stated as
 * reported, and a locked key makes connection metadata unavailable rather
 * than claiming a credential works.
 */
function Access({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [access, setAccess] = useState<AgentAccess | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [notServed, setNotServed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let live = true;
    setAccess(null);
    setFailure(null);
    setNotServed(false);
    api
      .agentAccess(c.alias)
      .then((data) => {
        if (live) setAccess(data);
      })
      .catch((error: unknown) => {
        if (!live) return;
        if (error instanceof ApiError && error.status === 501 && error.code === "not_implemented") setNotServed(true);
        else setFailure(error instanceof ApiError ? error.message : String(error));
      });
    return () => {
      live = false;
    };
  }, [c.alias, attempt]);
  const capabilities = c.detail?.agent.capabilities ?? null;
  const capabilityNames = capabilities ? Object.keys(capabilities).sort() : [];
  const custody = access?.custody ?? null;
  const isolated = custody !== null && custody.isolation !== "none";
  return (
    <div className="space-y-4">
      <section>
        <div className="ap-panel-h">
          <h3>{t("Capabilities")}</h3>
        </div>
        {capabilityNames.length > 0 ? (
          <ul className="text-label text-ink-300 space-y-0.5">
            {capabilityNames.map((name) => (
              <li key={name} className="num break-words">{name}</li>
            ))}
          </ul>
        ) : c.detailFailed && !c.detail ? (
          <p className="text-label text-ink-500">{t("Agent details are unavailable.")}</p>
        ) : reading(c) ? (
          <p className="text-label text-ink-500">{t("Loading agent details…")}</p>
        ) : (
          <p className="text-label text-ink-500">
            {t("No callable capability inventory is reported for this agent yet.")}
          </p>
        )}
      </section>

      <section>
        <div className="ap-panel-h">
          <h3>{t("Connections")}</h3>
        </div>
        {notServed ? (
          <p className="text-label text-ink-500">{t("This board doesn’t record connection access.")}</p>
        ) : failure ? (
          <p className="text-label text-warn" role="alert">
            {t(failure)}{" "}
            <button type="button" className="lnk" onClick={() => setAttempt((n) => n + 1)}>
              {t("Retry")}
            </button>
          </p>
        ) : access === null ? (
          <p className="text-label text-ink-500">{t("Reading connection access…")}</p>
        ) : access.grants.length === 0 ? (
          <p className="text-label text-ink-500">
            {t("This agent holds no connection grants. Credentials stay in custody; an agent receives only authorized operations.")}
          </p>
        ) : (
          <ul className="space-y-1">
            {access.grants.map((grant) => {
              const row = access.connections.find(
                (candidate) =>
                  candidate.provider === grant.platform && candidate.account === grant.account,
              );
              const usable =
                row !== undefined &&
                row.status.adapter_registered &&
                row.status.descriptor_available &&
                row.status.custody_available;
              return (
                <li key={`${grant.platform}:${grant.account}`} className="text-label min-w-0">
                  <span className="text-ink-200 num break-words">
                    {grant.platform} · {grant.account}
                  </span>
                  <span className="text-ink-500"> — {grant.scopes.join(", ")}</span>
                  <span className={usable ? "text-ink-400" : "text-warn"}>
                    {" · "}
                    {usable
                      ? t("connection available")
                      : row === undefined
                        ? t("connection not listed")
                        : t("connection unavailable")}
                  </span>
                </li>
              );
            })}
          </ul>
        )}
        {access?.connections_error ? (
          <p className="text-micro text-warn mt-1" role="status">
            {t("Connection metadata is unavailable while protected custody is locked — the grants above are still durable.")}
          </p>
        ) : null}
        <p className="text-micro text-ink-500 mt-1">
          {t("Network access is not checked here. These rows record authority, not a provider probe.")}
        </p>
      </section>

      <section>
        <div className="ap-panel-h">
          <h3>{t("Access & security")}</h3>
        </div>
        {custody === null ? (
          <p className="text-label text-ink-500">{t("Custody state is not reported.")}</p>
        ) : (
          <dl className="text-label space-y-1">
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Encrypted store")}</dt>
              <dd className="text-ink-200">{custody.configured ? t("configured") : t("not configured")}</dd>
            </div>
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Key session")}</dt>
              <dd className="text-ink-200">
                {custody.fenced ? t("fenced") : custody.unlocked ? t("unlocked") : t("locked")}
              </dd>
            </div>
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Runtime isolation")}</dt>
              <dd className={isolated ? "text-ink-200" : "text-warn"}>
                {isolated ? custody.isolation : t("none — storage only")}
              </dd>
            </div>
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Protected execution")}</dt>
              <dd className={custody.protected && isolated ? "text-ink-200" : "text-warn"}>
                {custody.protected && isolated ? t("reported protected") : t("unavailable")}
              </dd>
            </div>
          </dl>
        )}
        <p className="text-micro text-ink-500 mt-1">
          {t("Credentials, decryption and management permits never reach this agent. Changing grants or custody is the operator's action in Settings.")}
        </p>
        {c.writable && (
          <div className="flex flex-wrap gap-2 mt-2">
            <Button size="sm" onClick={() => navigate("/settings/permissions")}>
              {t("Master permissions")}
            </Button>
            <Button size="sm" onClick={() => navigate("/settings/connections")}>
              {t("Connections")}
            </Button>
          </div>
        )}
      </section>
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
