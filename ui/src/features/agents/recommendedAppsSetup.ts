import { useCallback, useEffect, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { resources } from "../../lib/resources";
import type { AgentRole, RoleRecommendedApp } from "../../lib/types";
import { nextAlias } from "./agentRoles";
import { loadPublicApp, loadPublicVersions, selectedRelease } from "../explorer/publicDirectory";
import {
  appExplorer,
  notifyAppsChanged,
  readInstallationsSnapshot,
  workspaceApps,
  type CatalogueLocator,
  type Installation,
} from "../workspace-apps/workspaceApps";

export type AppCatalogEntry =
  | { status: "loading" }
  | {
      status: "ready";
      locator: CatalogueLocator;
      title: string;
      publisher: string | null;
    }
  | { status: "unavailable" };

export interface AppBindingInfo {
  installId: string;
  bound: boolean;
  boundAgentId: string | null;
  boundAgentName: string | null;
  boundToProfile: boolean;
  unavailable: boolean;
}

export interface InstallBindResult {
  installId: string;
  boundAgentName: string | null;
  bindError: string | null;
}

export function errorMessage(error: unknown): string {
  if (error instanceof ApiError || error instanceof Error) return error.message;
  return String(error);
}

/** Splits recommended apps cleanly into Primary (`default_bind`) first and Optional second. */
export function partitionRecommendedApps(apps: readonly RoleRecommendedApp[]): {
  primary: RoleRecommendedApp[];
  optional: RoleRecommendedApp[];
} {
  const primary: RoleRecommendedApp[] = [];
  const optional: RoleRecommendedApp[] = [];
  for (const app of apps) {
    if (app.default_bind) primary.push(app);
    else optional.push(app);
  }
  return { primary, optional };
}

function activeInstallationMatch(
  rows: readonly Installation[] | null | undefined,
  appKey: string,
): Installation | undefined {
  return rows?.find(
    (row) => row.name === appKey && row.state !== "removed" && row.removed == null,
  );
}

/** Resolves the workspace installation id for an installed app key. */
export async function resolveInstallIdForKey(
  appKey: string,
  signal?: AbortSignal,
  prefetchedRows?: readonly Installation[] | null,
): Promise<string> {
  const fromPrefetched = activeInstallationMatch(prefetchedRows, appKey);
  if (fromPrefetched?.install_id) return fromPrefetched.install_id;
  const fromSnapshot = activeInstallationMatch(readInstallationsSnapshot(), appKey);
  if (fromSnapshot?.install_id) return fromSnapshot.install_id;
  try {
    const rows = await workspaceApps.installations(signal, true);
    const match = activeInstallationMatch(rows, appKey);
    if (match?.install_id) return match.install_id;
  } catch {
    // Fall back to canonical install_<appKey> when installation listing is unavailable.
  }
  return `install_${appKey}`;
}

/** Loads the verified catalog release locator for an uninstalled recommended app. */
export async function resolveRecommendedCatalogEntry(
  appKey: string,
  signal: AbortSignal,
): Promise<AppCatalogEntry> {
  try {
    const publicApp = await loadPublicApp(appKey, signal);
    if (!publicApp || !publicApp.installable) {
      return { status: "unavailable" };
    }
    const versions = await loadPublicVersions(publicApp, signal);
    const { release } = selectedRelease(versions, null);
    if (
      !versions.recommended_version ||
      !release ||
      !release.installable ||
      release.version !== versions.recommended_version ||
      !release.digest
    ) {
      return { status: "unavailable" };
    }
    return {
      status: "ready",
      locator: {
        id: publicApp.id,
        version: release.version,
        digest: release.digest,
      },
      title: publicApp.title || appKey,
      publisher: publicApp.listing.publisher ?? null,
    };
  } catch {
    return { status: "unavailable" };
  }
}

/** React hook loading verified public catalog entries for missing recommended apps when enabled. */
export function useRecommendedAppCatalog(
  appKeys: readonly string[],
  enabled: boolean,
): Record<string, AppCatalogEntry> {
  const [catalog, setCatalog] = useState<Record<string, AppCatalogEntry>>({});
  const keyToken = appKeys.join("\0");

  useEffect(() => {
    if (!enabled || !keyToken) return;
    const keys = keyToken.split("\0").filter(Boolean);
    const controller = new AbortController();
    setCatalog((prev) => {
      let changed = false;
      const next = { ...prev };
      for (const key of keys) {
        if (!next[key]) {
          next[key] = { status: "loading" };
          changed = true;
        }
      }
      return changed ? next : prev;
    });
    for (const key of keys) {
      void (async () => {
        const entry = await resolveRecommendedCatalogEntry(key, controller.signal);
        if (!controller.signal.aborted) {
          setCatalog((prev) => ({ ...prev, [key]: entry }));
        }
      })();
    }
    return () => controller.abort();
  }, [enabled, keyToken]);

  return catalog;
}

/** React hook checking live default-AI bindings for installed recommended apps. */
export function useInstalledAppBindings(
  apps: readonly RoleRecommendedApp[],
  installedKeys: Set<string> | null,
  installedIds: Record<string, string>,
  profileId: string | null,
  enabled: boolean,
): {
  bindings: Record<string, AppBindingInfo>;
  checking: boolean;
  recordBinding: (appKey: string, installId: string, agent: { id: string; name: string } | null) => void;
  refreshBindings: () => void;
} {
  const [bindings, setBindings] = useState<Record<string, AppBindingInfo>>({});
  const [checking, setChecking] = useState(false);
  const [epoch, setEpoch] = useState(0);

  const installedPrimaryToken = installedKeys
    ? apps
        .filter((app) => app.default_bind && (installedKeys.has(app.app_key) || Boolean(installedIds[app.app_key])))
        .map((app) => `${app.app_key}=${installedIds[app.app_key] ?? ""}`)
        .join("\0")
    : "";

  useEffect(() => {
    if (!enabled || !installedPrimaryToken) {
      setChecking(false);
      return;
    }
    const items = installedPrimaryToken.split("\0").filter(Boolean).map((entry) => {
      const idx = entry.indexOf("=");
      return {
        appKey: idx >= 0 ? entry.slice(0, idx) : entry,
        knownInstallId: idx >= 0 && entry.slice(idx + 1) ? entry.slice(idx + 1) : null,
      };
    });
    const controller = new AbortController();
    setChecking(true);

    void (async () => {
      let prefetchedRows: Installation[] | null = readInstallationsSnapshot();
      const needsLookup = items.some(
        (item) => !item.knownInstallId && !activeInstallationMatch(prefetchedRows, item.appKey),
      );
      if (needsLookup) {
        try {
          prefetchedRows = await workspaceApps.installations(controller.signal, true);
        } catch {
          // Canonical fallback handled in resolveInstallIdForKey.
        }
      }
      if (controller.signal.aborted) return;

      const results = await Promise.all(
        items.map(async ({ appKey, knownInstallId }) => {
          const installId =
            knownInstallId ??
            (await resolveInstallIdForKey(appKey, controller.signal, prefetchedRows));
          try {
            const sel = await workspaceApps.appAgent(installId, controller.signal);
            const activeAgent = sel.agent && !sel.stale ? sel.agent : null;
            const info: AppBindingInfo = {
              installId,
              bound: Boolean(activeAgent),
              boundAgentId: activeAgent?.id ?? null,
              boundAgentName: activeAgent?.name ?? null,
              boundToProfile: Boolean(profileId && activeAgent && activeAgent.id === profileId),
              unavailable: false,
            };
            return [appKey, info] as const;
          } catch {
            const info: AppBindingInfo = {
              installId,
              bound: false,
              boundAgentId: null,
              boundAgentName: null,
              boundToProfile: false,
              unavailable: true,
            };
            return [appKey, info] as const;
          }
        }),
      );

      if (controller.signal.aborted) return;
      setBindings((prev) => {
        const next = { ...prev };
        for (const [appKey, info] of results) {
          next[appKey] = info;
        }
        return next;
      });
      setChecking(false);
    })();

    return () => controller.abort();
  }, [enabled, epoch, installedPrimaryToken, profileId]);

  const recordBinding = useCallback(
    (appKey: string, installId: string, agent: { id: string; name: string } | null) => {
      setBindings((prev) => ({
        ...prev,
        [appKey]: {
          installId,
          bound: Boolean(agent),
          boundAgentId: agent?.id ?? null,
          boundAgentName: agent?.name ?? null,
          boundToProfile: Boolean(profileId && agent && agent.id === profileId),
          unavailable: false,
        },
      }));
    },
    [profileId],
  );

  const refreshBindings = useCallback(() => {
    setEpoch((n) => n + 1);
  }, []);

  return { bindings, checking, recordBinding, refreshBindings };
}

/** Binds an already-installed workspace app's default AI to `profile` if currently unassigned. */
export async function bindRecommendedApp(
  appKey: string,
  profile: { id: string; alias: string },
  knownInstallId?: string | null,
): Promise<{ installId: string; boundAgentName: string }> {
  const installId = knownInstallId || (await resolveInstallIdForKey(appKey));
  const current = await workspaceApps.appAgent(installId);
  if (!current.agent || current.stale) {
    const updated = await workspaceApps.setAppAgent(installId, current, profile.id);
    return {
      installId,
      boundAgentName: updated.agent?.name ?? profile.alias,
    };
  }
  return {
    installId,
    boundAgentName: current.agent.name,
  };
}

/** Installs a missing recommended app from its verified catalog release and optionally binds `profile`. */
export async function installRecommendedApp(
  app: RoleRecommendedApp,
  locator: CatalogueLocator,
  profile: { id: string; alias: string } | null,
): Promise<InstallBindResult> {
  const committed = await appExplorer.upload({
    expected_digest: locator.digest,
    catalogue: locator,
  });
  notifyAppsChanged();
  void resources.apps.refresh();

  if (!app.default_bind || !profile) {
    return {
      installId: committed.install_id,
      boundAgentName: null,
      bindError: null,
    };
  }

  try {
    const bound = await bindRecommendedApp(app.app_key, profile, committed.install_id);
    return {
      installId: committed.install_id,
      boundAgentName: bound.boundAgentName,
      bindError: null,
    };
  } catch (bindError) {
    return {
      installId: committed.install_id,
      boundAgentName: null,
      bindError: errorMessage(bindError),
    };
  }
}

export interface SpecialistMatchOption {
  role: AgentRole;
  existingProfile: { id: string; alias: string } | null;
  suggestedAlias: string;
}

/** Matches specialist roles whose `recommended_apps` declares `default_bind: true` for any key in `appKeys`. */
export function matchSpecialistOptions(
  roles: readonly AgentRole[] | null | undefined,
  profileSummaries: readonly {
    id: string;
    name: string;
    status: string;
    catalogue: string | null;
  }[],
  appKeys: readonly string[],
  extraTaken: Iterable<string> = [],
): SpecialistMatchOption[] {
  const keys = appKeys.filter(Boolean);
  if (!roles || keys.length === 0) return [];
  const matchingRoles = roles.filter((role) =>
    role.recommended_apps?.some((rec) => rec.default_bind && keys.includes(rec.app_key)),
  );
  if (matchingRoles.length === 0) return [];
  const taken = new Set<string>([
    ...profileSummaries.map((profile) => profile.name),
    ...extraTaken,
  ]);
  return matchingRoles.map((role) => {
    const existing = profileSummaries.find(
      (profile) => profile.status === "active" && profile.catalogue === role.id,
    );
    const suggestedAlias = existing ? existing.name : nextAlias(role.id, taken);
    if (!existing) taken.add(suggestedAlias);
    return {
      role,
      existingProfile: existing ? { id: existing.id, alias: existing.name } : null,
      suggestedAlias,
    };
  });
}
