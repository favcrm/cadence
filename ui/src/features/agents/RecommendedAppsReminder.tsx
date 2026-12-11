import { useMemo, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import type { AgentRole, HiredProfile, RoleRecommendedApp } from "../../lib/types";
import Link from "../../ui/Link";
import { isActiveInstalledApp } from "../apps/appViewModel";
import {
  bindRecommendedApp,
  errorMessage,
  installRecommendedApp,
  useInstalledAppBindings,
  useRecommendedAppCatalog,
  type AppCatalogEntry,
} from "./recommendedAppsSetup";

/** Persistent non-blocking reminder shown at the top of a hired specialist's profile
 *  while any primary (`default_bind: true`) workspace app is missing or unbound. */
export default function RecommendedAppsReminder({
  profile,
  role,
  canManage,
}: {
  profile: HiredProfile;
  role: AgentRole | null;
  canManage: boolean;
}) {
  const t = useTranslate();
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
  const primaryApps = useMemo(
    () => (role?.recommended_apps ?? []).filter((app) => app.default_bind),
    [role],
  );

  const [installedNow, setInstalledNow] = useState<Record<string, string>>({});
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const { bindings, recordBinding } = useInstalledAppBindings(
    primaryApps,
    installedApps,
    installedNow,
    profile.id,
    canManage && primaryApps.length > 0,
  );

  const isInstalled = (appKey: string) =>
    (installedApps?.has(appKey) ?? false) || Boolean(installedNow[appKey]);

  const missingPrimary =
    installedApps === null ? [] : primaryApps.filter((app) => !isInstalled(app.app_key));
  const unboundPrimary =
    installedApps === null
      ? []
      : primaryApps.filter((app) => {
          if (!isInstalled(app.app_key)) return false;
          const binding = bindings[app.app_key];
          return Boolean(binding && !binding.unavailable && !binding.bound);
        });

  const missingKeyList = useMemo(
    () => missingPrimary.map((app) => app.app_key),
    [missingPrimary],
  );
  const catalog = useRecommendedAppCatalog(
    missingKeyList,
    canManage && missingKeyList.length > 0,
  );

  if (!canManage || primaryApps.length === 0 || installedApps === null) {
    return null;
  }
  if (missingPrimary.length === 0 && unboundPrimary.length === 0) {
    return null;
  }

  const handleInstallAndBind = async (
    app: RoleRecommendedApp,
    entry: Extract<AppCatalogEntry, { status: "ready" }>,
  ) => {
    setBusyKey(app.app_key);
    setActionError(null);
    try {
      const result = await installRecommendedApp(app, entry.locator, {
        id: profile.id,
        alias: profile.alias,
      });
      setInstalledNow((prev) => ({ ...prev, [app.app_key]: result.installId }));
      if (result.boundAgentName) {
        recordBinding(app.app_key, result.installId, {
          id: profile.id,
          name: result.boundAgentName,
        });
      } else {
        recordBinding(app.app_key, result.installId, null);
      }
      if (result.bindError) {
        setActionError(
          t("Installed {app}, but could not set default AI: {error}")
            .replace("{app}", () => app.app_key)
            .replace("{error}", () => result.bindError!),
        );
      }
    } catch (installError) {
      setActionError(
        t("Could not install {app}: {error}")
          .replace("{app}", () => app.app_key)
          .replace("{error}", () => errorMessage(installError)),
      );
    } finally {
      setBusyKey(null);
    }
  };

  const handleBind = async (app: RoleRecommendedApp) => {
    setBusyKey(app.app_key);
    setActionError(null);
    try {
      const knownId = installedNow[app.app_key] ?? bindings[app.app_key]?.installId;
      const bound = await bindRecommendedApp(
        app.app_key,
        { id: profile.id, alias: profile.alias },
        knownId,
      );
      recordBinding(app.app_key, bound.installId, {
        id: profile.id,
        name: bound.boundAgentName,
      });
    } catch (bindError) {
      setActionError(
        t("Could not bind @{name}: {error}")
          .replace("{name}", () => profile.alias)
          .replace("{error}", () => errorMessage(bindError)),
      );
    } finally {
      setBusyKey(null);
    }
  };

  const missingNames = missingPrimary.map((app) => app.app_key).join(", ");
  const unboundNames = unboundPrimary.map((app) => app.app_key).join(", ");
  const headline =
    missingPrimary.length > 0
      ? (missingPrimary.length === 1
          ? t("Missing required app: {apps}")
          : t("Missing required apps: {apps}")
        ).replace("{apps}", () => missingNames)
      : (unboundPrimary.length === 1
          ? t("Primary app not bound yet: {apps}")
          : t("Primary apps not bound yet: {apps}")
        ).replace("{apps}", () => unboundNames);

  const detail =
    missingPrimary.length > 0
      ? t("@{name} needs its primary workspace app connected before handling app tasks.").replace(
          "{name}",
          () => profile.alias,
        )
      : t("Set @{name} as the default AI on its primary app so incoming work routes to it.").replace(
          "{name}",
          () => profile.alias,
        );

  return (
    <section
      className="ap-reminder-banner"
      role="status"
      data-recommended-apps-reminder={profile.alias}
    >
      <div className="ap-reminder-copy">
        <span className="ap-reminder-icon" aria-hidden="true">
          !
        </span>
        <div className="ap-reminder-text">
          <strong>{headline}</strong>
          <p>{detail}</p>
          {actionError ? (
            <p className="ap-reminder-error text-fail" role="alert">
              {actionError}
            </p>
          ) : null}
        </div>
      </div>

      <div className="ap-reminder-actions">
        {missingPrimary.map((app) => {
          const entry = catalog[app.app_key];
          if (entry?.status === "ready") {
            return (
              <button
                key={`install-${app.app_key}`}
                type="button"
                className="btn btn-sm btn-primary"
                data-reminder-install={app.app_key}
                disabled={busyKey !== null}
                onClick={() => void handleInstallAndBind(app, entry)}
              >
                {busyKey === app.app_key
                  ? t("Installing…")
                  : missingPrimary.length > 1
                    ? t("Install {app}").replace("{app}", () => app.app_key)
                    : t("Install now")}
              </button>
            );
          }
          if (entry?.status === "unavailable") {
            return (
              <Link
                key={`catalog-${app.app_key}`}
                className="btn btn-sm"
                href={`/apps/catalog/${encodeURIComponent(app.app_key)}`}
                data-reminder-catalog={app.app_key}
              >
                {missingPrimary.length > 1
                  ? t("Install {app}").replace("{app}", () => app.app_key)
                  : t("Install now")}
              </Link>
            );
          }
          return (
            <button key={`loading-${app.app_key}`} type="button" className="btn btn-sm" disabled>
              {t("Checking…")}
            </button>
          );
        })}

        {unboundPrimary.map((app) => (
          <button
            key={`bind-${app.app_key}`}
            type="button"
            className="btn btn-sm btn-primary"
            data-reminder-bind={app.app_key}
            disabled={busyKey !== null}
            onClick={() => void handleBind(app)}
          >
            {busyKey === app.app_key
              ? t("Binding…")
              : unboundPrimary.length > 1
                ? t("Set {app} default").replace("{app}", () => app.app_key)
                : t("Set as default AI")}
          </button>
        ))}
      </div>
    </section>
  );
}
