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
import { loadPublicApp, loadPublicVersions, selectedRelease } from "../explorer/publicDirectory";
import {
  appExplorer,
  notifyAppsChanged,
  readInstallationsSnapshot,
  workspaceApps,
  type CatalogueLocator,
} from "../workspace-apps/workspaceApps";
import type { HiredProfile, AgentRole, AgentRolesPayload, RoleRecommendedApp } from "../../lib/types";
import AgentAvatar from "./AgentAvatar";
import { HireGate } from "./RecruitCards";
import { aliasProblem, categoryLabel } from "./agentRoles";

/** The model a profile starts with: the runtime decides at launch. */
const INHERIT = "inherit";

type PairedCatalogEntry =
  | { status: "loading" }
  | {
      status: "ready";
      locator: CatalogueLocator;
      title: string;
      publisher: string | null;
    }
  | { status: "unavailable" };

type HireProgressStep = "installing" | "hiring" | "binding" | null;

type BindFailure = {
  appKey: string;
  installId: string;
  reason: string;
};

function errorText(error: unknown): string {
  if (error instanceof ApiError || error instanceof Error) return error.message;
  return String(error);
}

async function resolveInstallIdForKey(appKey: string): Promise<string> {
  const fromSnapshot = readInstallationsSnapshot()?.find(
    (row) => row.name === appKey && row.state !== "removed" && row.removed == null,
  );
  if (fromSnapshot?.install_id) return fromSnapshot.install_id;
  try {
    const rows = await workspaceApps.installations(undefined, true);
    const match = rows.find(
      (row) => row.name === appKey && row.state !== "removed" && row.removed == null,
    );
    if (match?.install_id) return match.install_id;
  } catch {
    // Fall back to canonical install_<appKey> when installation listing is unavailable.
  }
  return `install_${appKey}`;
}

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
  installedNow,
  pairedCatalog,
  pairedChecked,
  canInstallNow,
  saving,
  onTogglePaired,
  onClose,
}: {
  apps: RoleRecommendedApp[];
  installedApps: Set<string> | null;
  installedNow: Record<string, string>;
  pairedCatalog: Record<string, PairedCatalogEntry>;
  pairedChecked: Record<string, boolean>;
  canInstallNow: boolean;
  saving: boolean;
  onTogglePaired: (appKey: string, checked: boolean) => void;
  onClose: () => void;
}) {
  const t = useTranslate();
  if (apps.length === 0) return null;
  const missingApps =
    installedApps === null
      ? []
      : apps.filter((app) => !installedApps.has(app.app_key) && !installedNow[app.app_key]);
  return (
    <section className="rc-blk">
      <h4>{t("Recommended apps")}</h4>
      <div className="rc-app-list">
        {apps.map((app) => {
          const accessLabel = app.access === "draft" ? t("Read & draft") : t("Read-only");
          const justInstalled = Boolean(installedNow[app.app_key]);
          const isMissing = installedApps !== null && !installedApps.has(app.app_key) && !justInstalled;
          const catalogEntry = pairedCatalog[app.app_key];
          const pairedReady = canInstallNow && catalogEntry?.status === "ready";
          const pairedSelected = pairedReady && (pairedChecked[app.app_key] ?? true);
          const installLabel =
            installedApps === null
              ? null
              : justInstalled
                ? t("Installed")
                : isMissing
                  ? canInstallNow
                    ? pairedSelected
                      ? t("Install with hire")
                      : t("Review & install")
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
                      {isMissing && !pairedSelected ? " ↗" : ""}
                    </span>
                  </>
                ) : null}
              </span>
            </>
          );
          if (isMissing && !pairedSelected) {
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
            <div key={app.app_key} className={`rc-app-row ${isMissing ? "is-paired" : "is-ok"}`}>
              {rowInner}
            </div>
          );
        })}
      </div>
      {canInstallNow && missingApps.length > 0 ? (
        <div className="rc-paired-list">
          {missingApps.map((app) => {
            const entry = pairedCatalog[app.app_key];
            if (!entry || entry.status === "loading") return null;
            if (entry.status === "ready") {
              const checked = pairedChecked[app.app_key] ?? true;
              const title = entry.title || app.app_key;
              return (
                <label
                  key={app.app_key}
                  className="rc-paired-install"
                  data-paired-install-app={app.app_key}
                >
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={saving}
                    onChange={(event) => onTogglePaired(app.app_key, event.target.checked)}
                  />
                  <span className="rc-paired-install-copy">
                    <span className="rc-paired-install-title">
                      {(app.default_bind
                        ? t("Also install {app} (v{version}) & bind as default AI")
                        : t("Also install {app} (v{version})")
                      )
                        .replace("{app}", () => title)
                        .replace("{version}", () => entry.locator.version)}
                    </span>
                    <span className="rc-paired-install-meta">
                      {entry.publisher
                        ? t("Verified catalog release · {publisher}").replace(
                            "{publisher}",
                            () => entry.publisher!,
                          )
                        : t("Verified catalog release")}
                    </span>
                  </span>
                </label>
              );
            }
            return (
              <div
                key={app.app_key}
                className="rc-paired-fallback"
                data-paired-fallback-app={app.app_key}
              >
                <span>
                  {t("Catalog release details unavailable for {app}.").replace(
                    "{app}",
                    () => app.app_key,
                  )}
                </span>{" "}
                <Link
                  href={`/apps/catalog/${encodeURIComponent(app.app_key)}`}
                  onClick={onClose}
                >
                  {t("Open in Apps catalog")} ↗
                </Link>
              </div>
            );
          })}
        </div>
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
  const canInstallNow = hireBlock === null;
  const [alias, setAlias] = useState(suggested);
  const [job, setJob] = useState(startJob ?? role.instructions);
  const [saving, setSaving] = useState(false);
  const [progressStep, setProgressStep] = useState<HireProgressStep>(null);
  const [installingAppKey, setInstallingAppKey] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [model, setModel] = useState(INHERIT);
  const [models, setModels] = useState<string[]>([]);
  const [pairedCatalog, setPairedCatalog] = useState<Record<string, PairedCatalogEntry>>({});
  const [pairedChecked, setPairedChecked] = useState<Record<string, boolean>>({});
  const [installedNow, setInstalledNow] = useState<Record<string, string>>({});
  const installedNowRef = useRef<Record<string, string>>({});
  const createdProfileRef = useRef<HiredProfile | null>(null);
  const [bindPartial, setBindPartial] = useState<{
    profile: HiredProfile;
    failures: BindFailure[];
  } | null>(null);
  const nameInputRef = useRef<HTMLInputElement | null>(null);
  const problem = createdProfileRef.current ? null : aliasProblem(alias, taken);
  const blocked = hireBlock !== null || problem !== null;

  const missingRecommendedKeys = useMemo(() => {
    if (!canInstallNow || installedApps === null) return [];
    return recommendedApps
      .filter((app) => !installedApps.has(app.app_key) && !installedNow[app.app_key])
      .map((app) => app.app_key);
  }, [canInstallNow, installedApps, installedNow, recommendedApps]);
  const missingRecommendedKeyToken = missingRecommendedKeys.join("\0");

  useEffect(() => {
    if (!canInstallNow || !missingRecommendedKeyToken) return;
    const keys = missingRecommendedKeyToken.split("\0").filter(Boolean);
    const controller = new AbortController();
    setPairedCatalog((prev) => {
      const next = { ...prev };
      for (const key of keys) {
        if (!next[key]) next[key] = { status: "loading" };
      }
      return next;
    });
    for (const key of keys) {
      void (async () => {
        try {
          const publicApp = await loadPublicApp(key, controller.signal);
          if (!publicApp || !publicApp.installable) {
            if (!controller.signal.aborted) {
              setPairedCatalog((prev) => ({ ...prev, [key]: { status: "unavailable" } }));
            }
            return;
          }
          const versions = await loadPublicVersions(publicApp, controller.signal);
          const { release } = selectedRelease(versions, null);
          if (
            !versions.recommended_version ||
            !release ||
            !release.installable ||
            release.version !== versions.recommended_version ||
            !release.digest
          ) {
            if (!controller.signal.aborted) {
              setPairedCatalog((prev) => ({ ...prev, [key]: { status: "unavailable" } }));
            }
            return;
          }
          if (!controller.signal.aborted) {
            setPairedCatalog((prev) => ({
              ...prev,
              [key]: {
                status: "ready",
                locator: {
                  id: publicApp.id,
                  version: release.version,
                  digest: release.digest,
                },
                title: publicApp.title || key,
                publisher: publicApp.listing.publisher ?? null,
              },
            }));
          }
        } catch {
          if (!controller.signal.aborted) {
            setPairedCatalog((prev) => ({ ...prev, [key]: { status: "unavailable" } }));
          }
        }
      })();
    }
    return () => controller.abort();
  }, [canInstallNow, missingRecommendedKeyToken]);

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

  const appsToInstall = useMemo(() => {
    if (!canInstallNow || installedApps === null) return [];
    const list: Array<{
      app: RoleRecommendedApp;
      entry: Extract<PairedCatalogEntry, { status: "ready" }>;
    }> = [];
    for (const app of recommendedApps) {
      if (installedApps.has(app.app_key) || installedNow[app.app_key]) continue;
      const entry = pairedCatalog[app.app_key];
      if (entry?.status !== "ready") continue;
      if ((pairedChecked[app.app_key] ?? true) !== true) continue;
      list.push({ app, entry });
    }
    return list;
  }, [canInstallNow, installedApps, installedNow, pairedCatalog, pairedChecked, recommendedApps]);

  const hire = async () => {
    if (blocked || saving || bindPartial) return;
    setSaving(true);
    setErr(null);
    try {
      const name = alias.trim();

      // Step 1: Install checked missing recommended apps sequentially (idempotent across retries).
      for (const { app, entry } of appsToInstall) {
        if (installedNowRef.current[app.app_key]) continue;
        setProgressStep("installing");
        setInstallingAppKey(app.app_key);
        try {
          const committed = await appExplorer.upload({
            expected_digest: entry.locator.digest,
            catalogue: entry.locator,
          });
          const nextMap = { ...installedNowRef.current, [app.app_key]: committed.install_id };
          installedNowRef.current = nextMap;
          setInstalledNow(nextMap);
          notifyAppsChanged();
          void resources.apps.refresh();
        } catch (installError) {
          setErr(
            t("Could not install {app}: {error}")
              .replace("{app}", () => app.app_key)
              .replace("{error}", () => errorText(installError)),
          );
          return;
        }
      }

      // Step 2: Create the agent profile (skipped on retry if already created in this session).
      let profile = createdProfileRef.current;
      if (!profile) {
        setProgressStep("hiring");
        setInstallingAppKey(null);
        try {
          const created = await api.createAgentProfile({
            alias: name,
            catalogue: role.id,
            // The role's job is the default; only an edited job is sent.
            job: job !== role.instructions ? job : undefined,
            model: model !== INHERIT ? model : undefined,
          });
          profile = created.profile;
          createdProfileRef.current = profile;
          void resources.agents.refresh();
        } catch (hireError) {
          const installedKeys = Object.keys(installedNowRef.current);
          if (installedKeys.length > 0) {
            setErr(
              t("Installed {apps}, but adding @{name} failed: {error}. Retry to finish adding @{name}.")
                .replace("{apps}", () => installedKeys.join(", "))
                .replace("{name}", () => name)
                .replace("{error}", () => errorText(hireError)),
            );
          } else {
            setErr(errorText(hireError));
          }
          return;
        }
      }

      // Step 3: Best-effort bind default agent for recommended default_bind apps
      // (both freshly installed and already-installed apps without an active bound agent).
      const bindTargets = recommendedApps.filter(
        (app) =>
          app.default_bind &&
          (Boolean(installedNowRef.current[app.app_key]) || installedApps?.has(app.app_key) === true),
      );
      if (bindTargets.length > 0) {
        setProgressStep("binding");
        setInstallingAppKey(null);
        const failures: BindFailure[] = [];
        for (const app of bindTargets) {
          const installId =
            installedNowRef.current[app.app_key] ?? (await resolveInstallIdForKey(app.app_key));
          try {
            const current = await workspaceApps.appAgent(installId);
            if (!current.agent || current.stale) {
              await workspaceApps.setAppAgent(installId, current, profile.id);
            }
          } catch (bindError) {
            failures.push({
              appKey: app.app_key,
              installId,
              reason: errorText(bindError),
            });
          }
        }
        if (failures.length > 0) {
          setBindPartial({ profile, failures });
          return;
        }
      }

      onHired(profile, role);
    } finally {
      setProgressStep(null);
      setInstallingAppKey(null);
      setSaving(false);
    }
  };

  const why = hireBlock !== null ? t("Only the operator can hire.") : t("Nothing runs until a runtime connects.");
  const submitLabel = saving
    ? progressStep === "installing" && installingAppKey
      ? t("Installing {app}…").replace("{app}", () => installingAppKey)
      : progressStep === "binding"
        ? t("Binding default AI…")
        : t("Adding…")
    : appsToInstall.length === 1
      ? t("Install {app} & Add @{name}")
          .replace("{app}", () => appsToInstall[0].app.app_key)
          .replace("{name}", () => alias.trim())
      : appsToInstall.length > 1
        ? t("Install {count} apps & Add @{name}")
            .replace("{count}", () => String(appsToInstall.length))
            .replace("{name}", () => alias.trim())
        : t("Add {name}").replace("{name}", () => alias.trim());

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
        bindPartial ? (
          <div className="rc-hire-foot-row">
            <span className="rc-hire-foot-note">{t("Finish app binding anytime in Apps.")}</span>
            <div className="rc-hire-foot-actions">
              <Button
                variant="primary"
                size="sm"
                onClick={() => onHired(bindPartial.profile, role)}
              >
                {t("Done")}
              </Button>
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
      {bindPartial ? (
        <div className="rc-hire-body" role="status" data-hire-bind-partial="true">
          <div className="rc-paired-notice">
            <p className="rc-paired-notice-title">
              {t("Added @{name}.").replace("{name}", () => bindPartial.profile.alias)}
            </p>
            <p className="rc-paired-notice-body">
              {t(
                "Could not bind @{name} as default AI for {apps}: {reason}. Open app settings to bind it manually.",
              )
                .replace("{name}", () => bindPartial.profile.alias)
                .replace("{apps}", () => bindPartial.failures.map((f) => f.appKey).join(", "))
                .replace("{reason}", () => bindPartial.failures[0].reason)}
            </p>
            <div className="rc-paired-notice-links">
              {bindPartial.failures.map((failure) => (
                <Link
                  key={failure.appKey}
                  className="btn btn-sm"
                  href={`/apps/manage/${encodeURIComponent(failure.installId)}`}
                  onClick={() => onHired(bindPartial.profile, role)}
                >
                  {t("Open {app} settings").replace("{app}", () => failure.appKey)} ↗
                </Link>
              ))}
            </div>
          </div>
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
              disabled={saving || Boolean(createdProfileRef.current)}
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
            installedNow={installedNow}
            pairedCatalog={pairedCatalog}
            pairedChecked={pairedChecked}
            canInstallNow={canInstallNow}
            saving={saving}
            onTogglePaired={(appKey, checked) =>
              setPairedChecked((prev) => ({ ...prev, [appKey]: checked }))
            }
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
      )}
    </DrawerShell>
  );
}
