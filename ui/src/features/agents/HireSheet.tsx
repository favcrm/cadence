import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { isActiveInstalledApp } from "../apps/appViewModel";
import { HireBlock } from "../auth/WriteGate";
import { workspaceApps } from "../workspace-apps/workspaceApps";
import type { AgentRole, AgentRolesPayload, HiredProfile, RoleRecommendedApp } from "../../lib/types";
import AgentAvatar from "./AgentAvatar";
import { HireGate } from "./RecruitCards";
import { aliasProblem, categoryLabel } from "./agentRoles";
import {
  bindRecommendedApp,
  errorMessage,
  installRecommendedApp,
  partitionRecommendedApps,
  resolveInstallIdForKey,
  useInstalledAppBindings,
  useRecommendedAppCatalog,
  type AppBindingInfo,
  type AppCatalogEntry,
} from "./recommendedAppsSetup";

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
  bindings,
  canInstallNow,
}: {
  apps: RoleRecommendedApp[];
  installedApps: Set<string> | null;
  bindings: Record<string, AppBindingInfo>;
  canInstallNow: boolean;
}) {
  const t = useTranslate();
  if (apps.length === 0) return null;
  const { primary, optional } = partitionRecommendedApps(apps);
  const orderedApps = [...primary, ...optional];
  const hasMissingOrUnbound =
    installedApps !== null &&
    orderedApps.some((app) => {
      if (!installedApps.has(app.app_key)) return true;
      const binding = bindings[app.app_key];
      return app.default_bind && Boolean(binding && !binding.unavailable && !binding.bound);
    });

  return (
    <section className="rc-blk">
      <h4>{t("Recommended apps")}</h4>
      <div className="rc-app-list">
        {orderedApps.map((app) => {
          const accessLabel = app.access === "draft" ? t("Read & draft") : t("Read-only");
          const tierLabel = app.default_bind ? t("Primary app") : t("Optional");
          const installed = installedApps !== null && installedApps.has(app.app_key);
          const binding = bindings[app.app_key];
          const unboundPrimary =
            installed && app.default_bind && Boolean(binding && !binding.unavailable && !binding.bound);
          const boundPrimary =
            installed && app.default_bind && Boolean(binding && !binding.unavailable && binding.bound);

          const statusLabel =
            installedApps === null
              ? null
              : !installed
                ? t("Not installed")
                : unboundPrimary
                  ? t("Installed · Unbound")
                  : boundPrimary
                    ? t("Installed & Bound")
                    : t("Installed");

          const stateClass =
            installedApps === null
              ? ""
              : !installed
                ? "is-missing"
                : unboundPrimary
                  ? "is-unbound"
                  : "is-ok";

          return (
            <div
              key={app.app_key}
              className={`rc-app-row${stateClass ? ` ${stateClass}` : ""}`}
              data-recommended-app={app.app_key}
              data-recommended-tier={app.default_bind ? "primary" : "optional"}
            >
              <span className="rc-app-dot" aria-hidden="true" />
              <span className="rc-app-main">
                <span className="rc-app-name">{app.app_key}</span>
                <span className="rc-app-sep" aria-hidden="true">
                  {" · "}
                </span>
                <span className={`rc-app-tier${app.default_bind ? " is-primary" : ""}`}>
                  {tierLabel}
                </span>
                <span className="rc-app-sep" aria-hidden="true">
                  {" · "}
                </span>
                <span className="rc-app-access">{accessLabel}</span>
                {statusLabel ? (
                  <>
                    <span className="rc-app-sep" aria-hidden="true">
                      {" · "}
                    </span>
                    <span className="rc-app-status">{statusLabel}</span>
                  </>
                ) : null}
              </span>
            </div>
          );
        })}
      </div>
      {canInstallNow && hasMissingOrUnbound ? (
        <p className="rc-note">
          {t("Missing apps can be installed right after adding this specialist.")}
        </p>
      ) : null}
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
  onModelChange: (model: string) => void;
  onJobChange: (job: string) => void;
}) {
  const t = useTranslate();
  return (
    <details className="rc-customize">
      <summary>{t("Customize job, model & capabilities")}</summary>
      <div className="rc-customize-body">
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
        </label>

        <label className="rc-fld">
          <span className="rc-fld-head">
            <span className="lab">{t("Job")}</span>
            <span className="hint">{t("Pre-filled for the role. Edit or keep as is.")}</span>
          </span>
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

function CompanionAppRow({
  app,
  profileAlias,
  installed,
  binding,
  bindingChecking,
  catalogEntry,
  busy,
  anyBusy,
  rowError,
  onInstall,
  onBind,
  onFinishAndNavigate,
}: {
  app: RoleRecommendedApp;
  profileAlias: string;
  installed: boolean;
  binding: AppBindingInfo | undefined;
  bindingChecking: boolean;
  catalogEntry: AppCatalogEntry | undefined;
  busy: boolean;
  anyBusy: boolean;
  rowError: string | undefined;
  onInstall: (app: RoleRecommendedApp, entry: Extract<AppCatalogEntry, { status: "ready" }>) => void;
  onBind: (app: RoleRecommendedApp) => void;
  onFinishAndNavigate: () => void;
}) {
  const t = useTranslate();
  const accessLabel = app.access === "draft" ? t("Read & draft") : t("Read-only");
  const title = catalogEntry?.status === "ready" ? catalogEntry.title : app.app_key;

  const isUnboundPrimary =
    installed && app.default_bind && Boolean(binding && !binding.unavailable && !binding.bound);
  const isBoundPrimary =
    installed && app.default_bind && Boolean(binding && !binding.unavailable && binding.bound);
  const isDone = installed && (!app.default_bind || !binding || binding.unavailable || binding.bound);

  let statusLine: string;
  if (!installed) {
    if (catalogEntry?.status === "ready") {
      statusLine = catalogEntry.publisher
        ? t("Not installed · Verified v{version} · {publisher}")
            .replace("{version}", () => catalogEntry.locator.version)
            .replace("{publisher}", () => catalogEntry.publisher!)
        : t("Not installed · Verified v{version}").replace(
            "{version}",
            () => catalogEntry.locator.version,
          );
    } else if (catalogEntry?.status === "unavailable") {
      statusLine = t("Catalog release details unavailable for {app}.").replace(
        "{app}",
        () => app.app_key,
      );
    } else {
      statusLine = t("Checking catalog release…");
    }
  } else if (app.default_bind) {
    if (bindingChecking && !binding) {
      statusLine = t("Installed · Checking default AI…");
    } else if (isBoundPrimary && binding?.boundAgentName) {
      statusLine = t("Installed · Default AI: @{name}").replace(
        "{name}",
        () => binding.boundAgentName!,
      );
    } else if (isUnboundPrimary) {
      statusLine = t("Installed · No default AI assigned");
    } else {
      statusLine = t("Installed");
    }
  } else {
    statusLine = t("Installed");
  }

  return (
    <div
      className={`rc-companion-row${isDone ? " is-done" : ""}`}
      data-companion-app={app.app_key}
      data-companion-tier={app.default_bind ? "primary" : "optional"}
    >
      <div className="rc-companion-info">
        <div className="rc-companion-title-row">
          <strong>{title}</strong>
          <span className={`rc-app-tier${app.default_bind ? " is-primary" : ""}`}>
            {app.default_bind ? t("Primary app") : t("Optional")}
          </span>
          <span className="rc-companion-access">{accessLabel}</span>
        </div>
        <small>{statusLine}</small>
        {rowError ? (
          <div className="rc-companion-error" role="alert" data-companion-error={app.app_key}>
            <span>{rowError}</span>
            {installed && isUnboundPrimary && binding?.installId ? (
              <>
                {" "}
                <Link
                  href={`/apps/manage/${encodeURIComponent(binding.installId)}`}
                  onClick={onFinishAndNavigate}
                >
                  {t("Open {app} settings").replace("{app}", () => app.app_key)} ↗
                </Link>
              </>
            ) : null}
          </div>
        ) : null}
      </div>

      <div className="rc-companion-actions">
        {!installed ? (
          catalogEntry?.status === "ready" ? (
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={busy || anyBusy}
              data-companion-action={app.default_bind ? "install-bind" : "install"}
              data-app-key={app.app_key}
              onClick={() => onInstall(app, catalogEntry)}
            >
              {busy
                ? t("Installing…")
                : app.default_bind
                  ? t("Install & Bind")
                  : t("Install")}
            </button>
          ) : catalogEntry?.status === "unavailable" ? (
            <Link
              className="btn btn-sm"
              href={`/apps/catalog/${encodeURIComponent(app.app_key)}`}
              data-companion-fallback={app.app_key}
              onClick={onFinishAndNavigate}
            >
              {t("Open in Apps catalog")} ↗
            </Link>
          ) : (
            <button type="button" className="btn btn-sm" disabled>
              {t("Checking…")}
            </button>
          )
        ) : isUnboundPrimary ? (
          <button
            type="button"
            className="btn btn-sm btn-primary"
            disabled={busy || anyBusy}
            data-companion-action="bind"
            data-app-key={app.app_key}
            title={t("Set @{name} as default AI").replace("{name}", () => profileAlias)}
            onClick={() => onBind(app)}
          >
            {busy ? t("Binding…") : t("Set as default AI")}
          </button>
        ) : (
          <span className="rc-companion-done" data-companion-done-app={app.app_key}>
            {isBoundPrimary ? t("Connected ✓") : t("Installed ✓")}
          </span>
        )}
      </div>
    </div>
  );
}

/** Centered hire modal built on DrawerShell:
 *  Step 1 adds the agent profile cleanly; Step 2 offers generic multi-app install & bind. */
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
  const { primary: primaryApps, optional: optionalApps } = useMemo(
    () => partitionRecommendedApps(recommendedApps),
    [recommendedApps],
  );
  const canInstallNow = hireBlock === null;

  const [alias, setAlias] = useState(suggested);
  const [job, setJob] = useState(startJob ?? role.instructions);
  const [saving, setSaving] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [model, setModel] = useState(INHERIT);
  const [models, setModels] = useState<string[]>([]);
  const [hiredProfile, setHiredProfile] = useState<HiredProfile | null>(null);
  const [installedNow, setInstalledNow] = useState<Record<string, string>>({});
  const installedNowRef = useRef<Record<string, string>>({});
  const [rowBusyKey, setRowBusyKey] = useState<string | null>(null);
  const [bulkBusy, setBulkBusy] = useState(false);
  const [rowErrors, setRowErrors] = useState<Record<string, string>>({});

  const nameInputRef = useRef<HTMLInputElement | null>(null);
  const problem = hiredProfile ? null : aliasProblem(alias, taken);
  const blocked = hireBlock !== null || problem !== null;

  const isAppInstalled = (appKey: string) =>
    (installedApps?.has(appKey) ?? false) || Boolean(installedNow[appKey]);

  const missingKeysInStep2 = useMemo(() => {
    if (!hiredProfile || !canInstallNow || installedApps === null) return [];
    return recommendedApps
      .filter((app) => !installedApps.has(app.app_key) && !installedNow[app.app_key])
      .map((app) => app.app_key);
  }, [canInstallNow, hiredProfile, installedApps, installedNow, recommendedApps]);

  const catalog = useRecommendedAppCatalog(missingKeysInStep2, hiredProfile !== null && canInstallNow);
  const {
    bindings,
    checking: bindingChecking,
    recordBinding,
  } = useInstalledAppBindings(
    recommendedApps,
    installedApps,
    installedNow,
    hiredProfile?.id ?? null,
    recommendedApps.length > 0 && canInstallNow,
  );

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
    if (blocked || saving || hiredProfile) return;
    setSaving(true);
    setErr(null);
    try {
      const name = alias.trim();
      const created = await api.createAgentProfile({
        alias: name,
        catalogue: role.id,
        // The role's job is the default; only an edited job is sent.
        job: job !== role.instructions ? job : undefined,
        model: model !== INHERIT ? model : undefined,
      });
      const profile = created.profile;
      void resources.agents.refresh();

      let needsCompanionStep = false;
      if (canInstallNow && installedApps !== null && recommendedApps.length > 0) {
        for (const app of recommendedApps) {
          if (!installedApps.has(app.app_key)) {
            needsCompanionStep = true;
            break;
          }
          if (app.default_bind) {
            const existingBinding = bindings[app.app_key];
            if (existingBinding) {
              if (!existingBinding.unavailable && !existingBinding.bound) {
                needsCompanionStep = true;
                break;
              }
            } else {
              try {
                const installId = await resolveInstallIdForKey(app.app_key);
                const sel = await workspaceApps.appAgent(installId);
                const activeAgent = sel.agent && !sel.stale ? sel.agent : null;
                recordBinding(app.app_key, installId, activeAgent);
                if (!activeAgent) {
                  needsCompanionStep = true;
                  break;
                }
              } catch {
                // Binding endpoint unavailable on this board; keep fast close path when all apps exist.
              }
            }
          }
        }
      }

      if (needsCompanionStep) {
        setHiredProfile(profile);
        return;
      }

      onHired(profile, role);
    } catch (hireError) {
      setErr(errorMessage(hireError));
    } finally {
      setSaving(false);
    }
  };

  const installRow = async (
    app: RoleRecommendedApp,
    entry: Extract<AppCatalogEntry, { status: "ready" }>,
  ) => {
    if (!hiredProfile) return;
    setRowBusyKey(app.app_key);
    setRowErrors((prev) => {
      const next = { ...prev };
      delete next[app.app_key];
      return next;
    });
    try {
      const result = await installRecommendedApp(app, entry.locator, {
        id: hiredProfile.id,
        alias: hiredProfile.alias,
      });
      const nextInstalled = { ...installedNowRef.current, [app.app_key]: result.installId };
      installedNowRef.current = nextInstalled;
      setInstalledNow(nextInstalled);
      if (app.default_bind) {
        if (result.boundAgentName) {
          recordBinding(app.app_key, result.installId, {
            id: hiredProfile.id,
            name: result.boundAgentName,
          });
        } else {
          recordBinding(app.app_key, result.installId, null);
        }
      }
      if (result.bindError) {
        setRowErrors((prev) => ({
          ...prev,
          [app.app_key]: t("Installed {app}, but could not set default AI: {error}")
            .replace("{app}", () => app.app_key)
            .replace("{error}", () => result.bindError!),
        }));
      }
    } catch (installError) {
      setRowErrors((prev) => ({
        ...prev,
        [app.app_key]: t("Could not install {app}: {error}")
          .replace("{app}", () => app.app_key)
          .replace("{error}", () => errorMessage(installError)),
      }));
    } finally {
      setRowBusyKey(null);
    }
  };

  const bindRow = async (app: RoleRecommendedApp) => {
    if (!hiredProfile) return;
    setRowBusyKey(app.app_key);
    setRowErrors((prev) => {
      const next = { ...prev };
      delete next[app.app_key];
      return next;
    });
    try {
      const knownId = installedNowRef.current[app.app_key] ?? bindings[app.app_key]?.installId;
      const bound = await bindRecommendedApp(
        app.app_key,
        { id: hiredProfile.id, alias: hiredProfile.alias },
        knownId,
      );
      recordBinding(app.app_key, bound.installId, {
        id: hiredProfile.id,
        name: bound.boundAgentName,
      });
    } catch (bindError) {
      setRowErrors((prev) => ({
        ...prev,
        [app.app_key]: t("Could not bind @{name}: {error}")
          .replace("{name}", () => hiredProfile.alias)
          .replace("{error}", () => errorMessage(bindError)),
      }));
    } finally {
      setRowBusyKey(null);
    }
  };

  const missingPrimaryApps = primaryApps.filter((app) => !isAppInstalled(app.app_key));
  const missingReadyPrimaryApps = missingPrimaryApps.filter(
    (app) => catalog[app.app_key]?.status === "ready",
  );

  const installAllPrimary = async () => {
    if (!hiredProfile || bulkBusy || rowBusyKey) return;
    setBulkBusy(true);
    try {
      for (const app of missingPrimaryApps) {
        if (installedNowRef.current[app.app_key]) continue;
        const entry = catalog[app.app_key];
        if (entry?.status !== "ready") continue;
        await installRow(app, entry);
      }
    } finally {
      setBulkBusy(false);
    }
  };

  const pendingPrimaryCount = primaryApps.filter((app) => {
    if (!isAppInstalled(app.app_key)) return true;
    const binding = bindings[app.app_key];
    return Boolean(binding && !binding.unavailable && !binding.bound);
  }).length;
  const pendingOptionalCount = optionalApps.filter((app) => !isAppInstalled(app.app_key)).length;
  const hasPendingRecommended = pendingPrimaryCount > 0 || pendingOptionalCount > 0;
  const step2Busy = bulkBusy || rowBusyKey !== null;

  const finishStep2 = () => {
    if (!hiredProfile) {
      onClose();
      return;
    }
    onHired(hiredProfile, role);
  };

  const why = hireBlock !== null ? t("Only the operator can hire.") : t("Nothing runs until a runtime connects.");
  const submitLabel = saving
    ? t("Adding…")
    : t("Add @{name}").replace("{name}", () => alias.trim());

  return (
    <DrawerShell
      kind="hire"
      scrim="board"
      modal
      trapFocus
      size="md"
      initialFocus={hiredProfile ? undefined : nameInputRef}
      preventClose={saving || step2Busy}
      className="rc-hire-modal"
      scrimClassName="rc-hire-scrim"
      dataAttributes={{ "data-modal": "hire" }}
      label={hiredProfile ? t("Connect Workspace Apps") : role.title}
      avatar={<AgentAvatar slug="custom" look={role.look} size={44} active />}
      title={
        <span id="hire-title">
          {hiredProfile ? t("Connect Workspace Apps") : role.title}
        </span>
      }
      subtitle={
        hiredProfile
          ? `@${hiredProfile.alias} · ${role.title}`
          : `${t(categoryLabel(payload, role.category))} · ${t("built-in role")}`
      }
      onClose={hiredProfile ? finishStep2 : onClose}
      foot={
        hiredProfile ? (
          <div className="rc-hire-foot-row">
            <span className="rc-hire-foot-note">
              {pendingPrimaryCount > 0
                ? t("Skipped primary apps will show a reminder on @{name}'s profile.").replace(
                    "{name}",
                    () => hiredProfile.alias,
                  )
                : t("All primary apps connected for @{name}.").replace(
                    "{name}",
                    () => hiredProfile.alias,
                  )}
            </span>
            <div className="rc-hire-foot-actions">
              {hasPendingRecommended ? (
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  data-companion-later="true"
                  disabled={step2Busy}
                  onClick={finishStep2}
                >
                  {t("Do this later")}
                </button>
              ) : null}
              <button
                type="button"
                className="btn btn-sm btn-primary"
                data-companion-finish="true"
                disabled={step2Busy}
                onClick={finishStep2}
              >
                {t("Done")}
              </button>
            </div>
          </div>
        ) : (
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
                <span className="btn-label">{submitLabel}</span>
              </button>
            </div>
          </div>
        )
      }
    >
      {hiredProfile ? (
        <div className="rc-hire-body" data-hire-step="connect">
          <div className="rc-companion-banner" role="status">
            <strong>
              {t("Added @{name} to your workspace.").replace("{name}", () => hiredProfile.alias)}
            </strong>
            <p>{t("Connect its workspace apps below, or finish later from its profile.")}</p>
          </div>

          {primaryApps.length > 0 ? (
            <section className="rc-companion-group" data-companion-group="primary">
              <div className="rc-companion-group-head">
                <h4>{t("Primary apps · Auto-bind as default AI")}</h4>
                {missingPrimaryApps.length > 1 ? (
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-install-all-primary="true"
                    disabled={step2Busy || missingReadyPrimaryApps.length === 0}
                    onClick={() => void installAllPrimary()}
                  >
                    {bulkBusy
                      ? t("Installing primary apps…")
                      : t("Install all primary ({count})").replace("{count}", () =>
                          String(missingPrimaryApps.length),
                        )}
                  </button>
                ) : null}
              </div>
              <div className="rc-companion-list">
                {primaryApps.map((app) => (
                  <CompanionAppRow
                    key={app.app_key}
                    app={app}
                    profileAlias={hiredProfile.alias}
                    installed={isAppInstalled(app.app_key)}
                    binding={bindings[app.app_key]}
                    bindingChecking={bindingChecking}
                    catalogEntry={catalog[app.app_key]}
                    busy={rowBusyKey === app.app_key}
                    anyBusy={step2Busy}
                    rowError={rowErrors[app.app_key]}
                    onInstall={(target, entry) => void installRow(target, entry)}
                    onBind={(target) => void bindRow(target)}
                    onFinishAndNavigate={finishStep2}
                  />
                ))}
              </div>
            </section>
          ) : null}

          {optionalApps.length > 0 ? (
            <section className="rc-companion-group" data-companion-group="optional">
              <div className="rc-companion-group-head">
                <h4>{t("Optional companion apps")}</h4>
              </div>
              <div className="rc-companion-list">
                {optionalApps.map((app) => (
                  <CompanionAppRow
                    key={app.app_key}
                    app={app}
                    profileAlias={hiredProfile.alias}
                    installed={isAppInstalled(app.app_key)}
                    binding={bindings[app.app_key]}
                    bindingChecking={bindingChecking}
                    catalogEntry={catalog[app.app_key]}
                    busy={rowBusyKey === app.app_key}
                    anyBusy={step2Busy}
                    rowError={rowErrors[app.app_key]}
                    onInstall={(target, entry) => void installRow(target, entry)}
                    onBind={(target) => void bindRow(target)}
                    onFinishAndNavigate={finishStep2}
                  />
                ))}
              </div>
            </section>
          ) : null}
        </div>
      ) : (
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
              disabled={saving}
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
            bindings={bindings}
            canInstallNow={canInstallNow}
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
      )}
    </DrawerShell>
  );
}
