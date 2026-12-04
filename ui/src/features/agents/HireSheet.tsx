import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { isActiveInstalledApp } from "../apps/appViewModel";
import { HireBlock } from "../auth/WriteGate";
import type { HiredProfile, AgentRole, AgentRolesPayload, RoleRecommendedApp } from "../../lib/types";
import AgentAvatar from "./AgentAvatar";
import { HireGate } from "./RecruitCards";
import { aliasProblem, categoryLabel } from "./agentRoles";

/** The model a profile starts with: the runtime decides at launch. */
const INHERIT = "inherit";

function Chip({ text, planned = false }: { text: string; planned?: boolean }) {
  const t = useTranslate();
  return (
    <span className={`rc-kst${planned ? " planned" : ""}`}>
      {t(text)}
      {planned ? ` · ${t("planned")}` : ""}
    </span>
  );
}

function RecommendedAppsSection({
  apps,
  installedApps,
  canInstallNow,
  onClose,
}: {
  apps: RoleRecommendedApp[];
  installedApps: Set<string> | null;
  canInstallNow: boolean;
  onClose: () => void;
}) {
  const t = useTranslate();
  if (apps.length === 0) return null;
  return (
    <section className="rc-blk">
      <h4>{t("Recommended apps")}</h4>
      <div className="rc-app-list">
        {apps.map((app) => {
          const accessLabel = app.access === "draft" ? t("Read & draft") : t("Read-only");
          const isMissing = installedApps !== null && !installedApps.has(app.app_key);
          const installLabel =
            installedApps === null
              ? null
              : isMissing
                ? canInstallNow
                  ? t("Review & install")
                  : t("Install later")
                : t("Installed");
          const rowInner = (
            <>
              <span className="rc-app-dot" aria-hidden="true" />
              <span className="rc-app-main">
                <span className="rc-app-name">{app.app_key}</span>
                <span className="rc-app-sep" aria-hidden="true">
                  {" · "}
                </span>
                <span className="rc-app-access">{accessLabel}</span>
                {installLabel ? (
                  <>
                    <span className="rc-app-sep" aria-hidden="true">
                      {" · "}
                    </span>
                    <span className="rc-app-status">
                      {installLabel}
                      {isMissing ? " ↗" : ""}
                    </span>
                  </>
                ) : null}
              </span>
            </>
          );
          if (isMissing) {
            return (
              <Link
                key={app.app_key}
                href={`/apps/catalog/${encodeURIComponent(app.app_key)}`}
                className="rc-app-row is-missing"
                data-install-recommended-app={app.app_key}
                onClick={onClose}
              >
                {rowInner}
              </Link>
            );
          }
          return (
            <div key={app.app_key} className="rc-app-row is-ok">
              {rowInner}
            </div>
          );
        })}
      </div>
    </section>
  );
}

function HireGuardrails({ hasStarterPlaybook }: { hasStarterPlaybook: boolean }) {
  const t = useTranslate();
  return (
    <div className="rc-guardrails">
      <div className="rc-guardrail-item">
        <span className="rc-guard-dot" aria-hidden="true" />
        <span>{t("Owner approval required before external sends")}</span>
      </div>
      {hasStarterPlaybook ? (
        <div className="rc-guardrail-item">
          <span className="rc-guard-dot is-info" aria-hidden="true" />
          <span>{t("Starter playbook seeded at hire")}</span>
        </div>
      ) : null}
    </div>
  );
}

function CustomizeCapabilities({
  role,
  hasRecommendedApps,
  model,
  models,
  job,
  onModelChange,
  onJobChange,
}: {
  role: AgentRole;
  hasRecommendedApps: boolean;
  model: string;
  models: string[];
  job: string;
  onModelChange: (next: string) => void;
  onJobChange: (next: string) => void;
}) {
  const t = useTranslate();
  const summaryStats = `${role.skills.length} ${t("Skills")} · ${role.tools.length} ${t("Tools")}`;
  return (
    <details
      className="rc-hire-adv"
      onToggle={(event) => {
        if (event.currentTarget.open && typeof event.currentTarget.scrollIntoView === "function") {
          event.currentTarget.scrollIntoView({ block: "nearest", behavior: "smooth" });
        }
      }}
    >
      <summary>
        <span className="rc-hire-adv-title">{t("Customize job, model & capabilities")}</span>
        <span className="rc-hire-adv-meta">{summaryStats}</span>
      </summary>

      <div className="rc-hire-adv-body">
        <label className="rc-fld">
          <span className="lab">{t("Model")}</span>
          <select className="field" value={model} onChange={(event) => onModelChange(event.target.value)}>
            <option value={INHERIT}>{t("Inherit from the runtime")}</option>
            {models.map((id) => (
              <option key={id} value={id}>
                {id}
              </option>
            ))}
          </select>
          <span className="hint">{t("A model you pick is used as chosen or refused, never swapped.")}</span>
        </label>

        <label className="rc-fld">
          <span className="lab">{t("Job (its standing instructions)")}</span>
          <textarea
            className="field rc-text"
            value={job}
            onChange={(event) => onJobChange(event.target.value)}
          />
        </label>

        <div className="rc-cap-grid">
          <div className="rc-blk">
            <h4>{t("What it knows")}</h4>
            <div className="rc-kst-row">
              <Chip text="Workspace wiki" />
              <Chip text="Project notes of the ticket it works on" />
              {role.context_seed ? <Chip text="Starter playbook seeded at hire" /> : null}
            </div>
          </div>

          <div className="rc-blk">
            <h4>{t("Skills")}</h4>
            <div className="rc-kst-row">
              {role.skills.map((skill) => (
                <span key={skill} className="rc-kst">
                  {skill}
                </span>
              ))}
            </div>
            <p className="rc-note">
              {role.skills.length > 0
                ? t("Role skills and connected app skills load on demand in each session.")
                : t("Uses its role instructions and connected app skills on demand.")}
            </p>
          </div>

          <div className="rc-blk rc-cap-span">
            <h4>{t("Tools")}</h4>
            <div className="rc-kst-row">
              {role.tools.map((tool) => (
                <Chip key={tool} text={tool} />
              ))}
            </div>
            {hasRecommendedApps ? (
              <p className="rc-note">
                {t(
                  "Bound apps restrict which workspace apps this specialist can call. Install missing apps anytime in Apps.",
                )}
              </p>
            ) : null}
            {role.disabled_tools && role.disabled_tools.length > 0 ? (
              <p className="rc-note">
                {t("Disabled tool groups: {groups}").replace("{groups}", () =>
                  role.disabled_tools!.join(", "),
                )}
              </p>
            ) : null}
            <p className="rc-note">
              {t("Not copied: logins, API keys, MCP servers. Connect them after hiring.")}
            </p>
          </div>
        </div>

        <dl className="rc-kv rc-hire-meta">
          <dt>{t("team role")}</dt>
          <dd>{role.team_role}</dd>
          <dt>{t("catalogue")}</dt>
          <dd>
            {role.id} {t("(recorded on the profile)")}
          </dd>
          <dt>{t("look")}</dt>
          <dd>{role.look}</dd>
        </dl>
      </div>
    </details>
  );
}

/** Centered hire modal built on DrawerShell: single-column flow above the
 *  fold with Model and capability details tucked into Customize. */
export default function HireSheet({
  role,
  payload,
  alias: suggested,
  job: startJob,
  taken,
  onClose,
  onHired,
}: {
  role: AgentRole;
  payload: AgentRolesPayload;
  alias: string;
  /** A prefilled job (a proposal's); the role's own when absent. */
  job?: string;
  taken: string[];
  onClose: () => void;
  onHired: (profile: HiredProfile, role: AgentRole) => void;
}) {
  const t = useTranslate();
  const hireBlock = useContext(HireBlock);
  const appsState = useQuery(resources.apps);
  const installedApps = useMemo(
    () =>
      appsState.data
        ? new Set(
            appsState.data
              .filter((app) => isActiveInstalledApp(app))
              .map((app) => app.name)
              .filter((name): name is string => typeof name === "string"),
          )
        : null,
    [appsState.data],
  );
  const recommendedApps = role.recommended_apps ?? [];
  const [alias, setAlias] = useState(suggested);
  const [job, setJob] = useState(startJob ?? role.instructions);
  const [saving, setSaving] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [model, setModel] = useState(INHERIT);
  const [models, setModels] = useState<string[]>([]);
  const nameInputRef = useRef<HTMLInputElement | null>(null);
  const problem = aliasProblem(alias, taken);
  const blocked = hireBlock !== null || problem !== null;

  // The registered models are an optional choice inside Customize: a failed
  // read leaves the modal on "Inherit from the runtime", which never blocks a hire.
  useEffect(() => {
    let live = true;
    api
      .agentSettings()
      .then((snapshot) => live && setModels(snapshot.config.models.map((m) => m.id)))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);

  const hire = async () => {
    if (blocked || saving) return;
    setSaving(true);
    setErr(null);
    try {
      const name = alias.trim();
      const { profile } = await api.createAgentProfile({
        alias: name,
        catalogue: role.id,
        // The role's job is the default; only an edited job is sent.
        job: job !== role.instructions ? job : undefined,
        model: model !== INHERIT ? model : undefined,
      });
      onHired(profile, role);
    } catch (error) {
      setErr(error instanceof ApiError || error instanceof Error ? error.message : String(error));
    } finally {
      setSaving(false);
    }
  };

  const why = hireBlock !== null ? t("Only the operator can hire.") : t("Nothing runs until a runtime connects.");

  return (
    <DrawerShell
      kind="hire"
      scrim="board"
      modal
      trapFocus
      size="md"
      initialFocus={nameInputRef}
      preventClose={saving}
      className="rc-hire-modal"
      scrimClassName="rc-hire-scrim"
      dataAttributes={{ "data-modal": "hire" }}
      label={role.title}
      avatar={<AgentAvatar slug="custom" look={role.look} size={44} active />}
      title={<span id="hire-title">{role.title}</span>}
      subtitle={`${t(categoryLabel(payload, role.category))} · ${t("built-in role")}`}
      onClose={onClose}
      foot={
        <div className="rc-hire-foot-row">
          {err ? (
            <span className="rc-hire-foot-note text-fail" role="alert">
              {err}
            </span>
          ) : (
            <span className="rc-hire-foot-note">{why}</span>
          )}
          <div className="rc-hire-foot-actions">
            <Button variant="ghost" size="sm" onClick={onClose} disabled={saving}>
              {t("Cancel")}
            </Button>
            <button
              type="submit"
              form="hire-agent-form"
              className="btn btn-sm btn-primary"
              disabled={blocked || saving}
              aria-busy={saving || undefined}
              title={hireBlock ?? undefined}
            >
              {saving && <span className="btn-spin" aria-hidden="true" />}
              <span className="btn-label">
                {saving ? t("Adding…") : t("Add {name}").replace("{name}", () => alias.trim())}
              </span>
            </button>
          </div>
        </div>
      }
    >
      <form
        noValidate
        id="hire-agent-form"
        className="rc-hire-body"
        onSubmit={(event) => {
          event.preventDefault();
          void hire();
        }}
      >
        <HireGate reason={hireBlock} />

        <section className="rc-blk">
          <h4>{t("What it does")}</h4>
          <ul className="rc-does">
            {role.does.map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        </section>

        <label className="rc-fld rc-hire-name">
          <span className="rc-fld-head">
            <span className="lab">{t("Name")}</span>
            {problem === null ? (
              <span className="hint">
                {t("How you will mention it: @{name}").replace("{name}", () => alias.trim())}
              </span>
            ) : null}
          </span>
          <input
            ref={nameInputRef}
            className="field"
            value={alias}
            aria-invalid={problem !== null}
            onChange={(event) => setAlias(event.target.value)}
          />
          {problem ? (
            <span className="bad" role="alert">
              {t(problem)}
            </span>
          ) : null}
        </label>

        <RecommendedAppsSection
          apps={recommendedApps}
          installedApps={installedApps}
          canInstallNow={hireBlock === null}
          onClose={onClose}
        />

        <HireGuardrails hasStarterPlaybook={Boolean(role.context_seed)} />

        <CustomizeCapabilities
          role={role}
          hasRecommendedApps={recommendedApps.length > 0}
          model={model}
          models={models}
          job={job}
          onModelChange={setModel}
          onJobChange={setJob}
        />
      </form>
    </DrawerShell>
  );
}
