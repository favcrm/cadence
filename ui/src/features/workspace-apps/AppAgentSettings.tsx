import { useEffect, useMemo, useRef, useState } from "react";
import { api, ApiError } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, onPrivateSessionReset } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import type { AgentRole } from "../../lib/types";
import Button from "../../ui/Button";
import AgentAvatar from "../agents/AgentAvatar";
import { errorMessage, matchSpecialistOptions } from "../agents/recommendedAppsSetup";
import {
  workspaceApps,
  type AgentProfileSummary,
  type AppAgentSelection,
} from "./workspaceApps";

type Failure = "sign-in" | "unavailable";
type Snapshot = {
  installedDigest: string;
  binding: AppAgentSelection;
  profiles: Map<string, string>;
  profileSummaries: AgentProfileSummary[];
  roles: AgentRole[];
  extraTaken: string[];
};

function buildProfilesMap(summaries: readonly AgentProfileSummary[]): Map<string, string> {
  const profiles = new Map<string, string>();
  for (const profile of summaries) {
    if (profile.status === "active") profiles.set(profile.id, profile.name);
  }
  return profiles;
}

export function AppAgentSettings({
  installId,
  appName,
  installedDigest,
  busy,
}: {
  installId: string;
  appName?: string | null;
  installedDigest: string;
  busy: boolean;
}) {
  const t = useTranslate();
  const inFlight = useRef<AbortController | null>(null);
  const [observed, setSnapshot] = useState<Snapshot | null>(null);
  // Undefined follows the current server value. An empty string is an explicit clear.
  const [draft, setDraft] = useState<string>();
  const [failure, setFailure] = useState<Failure | null>(null);
  const [pending, setPending] = useState(true);
  const [notice, setNotice] = useState<"conflict" | "unconfirmed" | "saved" | null>(null);
  const [reload, setReload] = useState(0);
  const [createdByRole, setCreatedByRole] = useState<
    Record<string, { id: string; alias: string }>
  >({});
  const [pairBusyRoleId, setPairBusyRoleId] = useState<string | null>(null);
  const [pairError, setPairError] = useState<string | null>(null);

  useEffect(() => {
    setCreatedByRole({});
    setPairError(null);
    setPairBusyRoleId(null);
  }, [installId, appName, installedDigest]);

  useEffect(() => {
    const controller = new AbortController();
    inFlight.current = controller;
    setPending(true);
    setFailure(null);
    // A confirmed save on the previous package is no longer current.
    setNotice((previous) => (previous === "saved" ? null : previous));
    const clearPrivate = () => {
      inFlight.current?.abort();
      inFlight.current = null;
      setSnapshot(null);
      setDraft(undefined);
      setNotice(null);
      setCreatedByRole({});
      setPairError(null);
      setPairBusyRoleId(null);
      setFailure("sign-in");
      setPending(false);
    };
    const stopPause = onPrivateReadsPaused(clearPrivate);
    const stopReset = onPrivateSessionReset(clearPrivate);
    void (async () => {
      try {
        // Read the private binding first; a host that doesn't offer it need not read the roster.
        const binding = await workspaceApps.appAgent(installId, controller.signal);
        const [profileSummaries, rolesPayload, agentsPayload] = await Promise.all([
          workspaceApps.activeAgentProfileSummaries(controller.signal),
          appName ? api.agentRoles().catch(() => null) : Promise.resolve(null),
          appName ? api.agents().catch(() => null) : Promise.resolve(null),
        ]);
        const extraTaken = [
          ...(agentsPayload?.agents ?? []).map((agent) => agent.alias),
          ...(agentsPayload?.profiles ?? []).map((profile) => profile.alias),
        ];
        if (!controller.signal.aborted) {
          setSnapshot({
            installedDigest,
            binding,
            profiles: buildProfilesMap(profileSummaries),
            profileSummaries,
            roles: rolesPayload?.roles ?? [],
            extraTaken,
          });
        }
      } catch (error) {
        if (!controller.signal.aborted) {
          setFailure(
            error instanceof ApiError && error.status === 401 ? "sign-in" : "unavailable",
          );
        }
      } finally {
        if (inFlight.current === controller) {
          inFlight.current = null;
          setPending(false);
        }
      }
    })();
    return () => {
      inFlight.current?.abort();
      inFlight.current = null;
      stopPause();
      stopReset();
    };
  }, [installId, appName, installedDigest, reload]);

  const packageChanged = observed !== null && observed.installedDigest !== installedDigest;
  const snapshot = packageChanged ? null : observed;
  const binding = snapshot?.binding;
  const committed = binding?.agent?.id ?? "";
  const value = draft ?? committed;
  const dirty = draft !== undefined && (draft !== committed || binding?.stale === true);
  const canSave =
    !!snapshot &&
    !pending &&
    !busy &&
    pairBusyRoleId === null &&
    (dirty || binding?.stale === true) &&
    (value === "" || snapshot.profiles.has(value));

  const isBound = Boolean(binding?.agent && !binding.stale);
  const specialistOptions = useMemo(() => {
    if (!snapshot || !appName || isBound) return [];
    return matchSpecialistOptions(
      snapshot.roles,
      snapshot.profileSummaries,
      [appName],
      snapshot.extraTaken,
    );
  }, [appName, isBound, snapshot]);

  async function save() {
    if (!canSave || !snapshot || inFlight.current) return;
    const controller = new AbortController();
    inFlight.current = controller;
    setPending(true);
    setNotice(null);
    setPairError(null);
    try {
      const updatedBinding = await workspaceApps.setAppAgent(
        installId,
        snapshot.binding,
        value || null,
        controller.signal,
      );
      if (controller.signal.aborted) return;
      setSnapshot({ ...snapshot, binding: updatedBinding });
      setDraft(undefined);
      setNotice("saved");
    } catch (error) {
      if (controller.signal.aborted) return;
      // A 409 or a lost/malformed acknowledgement is not proof the write did
      // nothing. Drop the old receipt, keep the requested choice, read back,
      // and require a new explicit Save before applying it again.
      setSnapshot(null);
      setDraft(value);
      if (error instanceof ApiError && [401, 403].includes(error.status)) {
        setDraft(undefined);
        setFailure(error.status === 401 ? "sign-in" : "unavailable");
        return;
      }
      setNotice(error instanceof ApiError && error.status === 409 ? "conflict" : "unconfirmed");
      setReload((count) => count + 1);
    } finally {
      if (inFlight.current === controller) {
        inFlight.current = null;
        setPending(false);
      }
    }
  }

  async function bindSpecialist(profile: { id: string; alias: string }, signal: AbortSignal) {
    if (!snapshot || signal.aborted) return;
    const updatedBinding = await workspaceApps.setAppAgent(
      installId,
      snapshot.binding,
      profile.id,
      signal,
    );
    if (signal.aborted) return;
    setSnapshot((prev) => (prev ? { ...prev, binding: updatedBinding } : prev));
    setDraft(undefined);
    setNotice("saved");
  }

  async function handleBindExisting(
    role: AgentRole,
    existing: { id: string; alias: string },
  ) {
    if (!snapshot || pending || busy || pairBusyRoleId !== null || inFlight.current) return;
    const controller = new AbortController();
    inFlight.current = controller;
    setPairBusyRoleId(role.id);
    setPairError(null);
    setNotice(null);
    try {
      await bindSpecialist(existing, controller.signal);
    } catch (error) {
      if (controller.signal.aborted) return;
      if (error instanceof ApiError && [401, 403].includes(error.status)) {
        setFailure(error.status === 401 ? "sign-in" : "unavailable");
        return;
      }
      if (error instanceof ApiError && error.status === 409) {
        setNotice("conflict");
        setReload((count) => count + 1);
      }
      setPairError(
        t("Could not bind @{alias} as default AI: {reason}.")
          .replace("{alias}", () => existing.alias)
          .replace("{reason}", () => errorMessage(error)),
      );
    } finally {
      if (inFlight.current === controller) {
        inFlight.current = null;
      }
      if (!controller.signal.aborted) {
        setPairBusyRoleId(null);
      }
    }
  }

  async function handleCreateAndBind(role: AgentRole, aliasToCreate: string) {
    if (!snapshot || pending || busy || pairBusyRoleId !== null || inFlight.current) return;
    const controller = new AbortController();
    inFlight.current = controller;
    setPairBusyRoleId(role.id);
    setPairError(null);
    setNotice(null);
    let created: { id: string; alias: string } | null = null;
    try {
      const result = await api.createAgentProfile({
        alias: aliasToCreate,
        catalogue: role.id,
      });
      if (controller.signal.aborted) return;
      created = { id: result.profile.id, alias: result.profile.alias };
      const createdProfile = created;
      setCreatedByRole((prev) => ({ ...prev, [role.id]: createdProfile }));
      setSnapshot((prev) => {
        if (!prev) return prev;
        const nextProfiles = new Map(prev.profiles);
        nextProfiles.set(createdProfile.id, createdProfile.alias);
        const nextSummaries: AgentProfileSummary[] = prev.profileSummaries.some(
          (item) => item.id === createdProfile.id,
        )
          ? prev.profileSummaries
          : [
              ...prev.profileSummaries,
              {
                id: createdProfile.id,
                name: createdProfile.alias,
                status: "active",
                catalogue: role.id,
              },
            ];
        return { ...prev, profiles: nextProfiles, profileSummaries: nextSummaries };
      });
      void resources.agents.refresh();

      await bindSpecialist(created, controller.signal);
    } catch (error) {
      if (controller.signal.aborted) return;
      if (error instanceof ApiError && [401, 403].includes(error.status)) {
        setFailure(error.status === 401 ? "sign-in" : "unavailable");
        return;
      }
      if (error instanceof ApiError && error.status === 409) {
        setNotice("conflict");
        setReload((count) => count + 1);
      }
      const reason = errorMessage(error);
      setPairError(
        created
          ? t("Added @{alias}, but could not bind it as default AI: {reason}.")
              .replace("{alias}", () => created!.alias)
              .replace("{reason}", () => reason)
          : t("Could not add @{alias}: {reason}.")
              .replace("{alias}", () => aliasToCreate)
              .replace("{reason}", () => reason),
      );
    } finally {
      if (inFlight.current === controller) {
        inFlight.current = null;
      }
      if (!controller.signal.aborted) {
        setPairBusyRoleId(null);
      }
    }
  }

  return (
    <section className="card mcard wa-stack" aria-label={t("Default app agent")}>
      <h3>{t("Default app agent")}</h3>
      <p className="wa-muted">
        {t("This choice applies only to your app conversations. It does not change tool access.")}
      </p>
      {failure && (
        <div className="wa-stack">
          <p className="wa-alert" role="alert">
            {failure === "sign-in"
              ? t("Sign in again to manage your default app agent.")
              : t("Default app agent settings are unavailable on this board.")}
          </p>
          <Button
            onClick={() => {
              setFailure(null);
              setPending(true);
              setReload((count) => count + 1);
            }}
          >
            {t("Retry")}
          </Button>
        </div>
      )}
      {(pending || packageChanged) && !snapshot && !failure && (
        <p role="status">{t("Loading…")}</p>
      )}
      {notice && !(packageChanged && notice === "saved") && (
        <p role="status" className={notice === "saved" ? "wa-muted" : "wa-alert"}>
          {notice === "saved"
            ? t("Default app agent saved.")
            : notice === "conflict"
              ? t("The app or selection changed. Review the current setting before saving again.")
              : t("The save could not be confirmed. Check the current setting before trying again.")}
        </p>
      )}
      {snapshot && (
        <form
          noValidate
          className="wa-stack"
          onSubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          {isBound && snapshot.binding.agent ? (
            <div className="wa-bound-status-row">
              <span
                className="wa-bound-chip"
                data-app-agent-bound-chip={snapshot.binding.agent.name}
              >
                <span className="wa-bound-dot" aria-hidden="true" />
                <span>@{snapshot.binding.agent.name}</span>
              </span>
              <p className="wa-muted">
                {t("Current agent: {name}").replace("{name}", () => snapshot.binding.agent!.name)}
              </p>
            </div>
          ) : (
            <p className="wa-muted">
              {snapshot.binding.stale
                ? t("The previous selection is no longer current. Choose an active profile or clear it.")
                : t("No default agent is selected.")}
            </p>
          )}

          {specialistOptions.length > 0 && appName && (
            <div className="wa-specialist-card" data-app-agent-suggestions={appName}>
              <div className="wa-specialist-card-head">
                <strong>{t("Recommended AI specialist")}</strong>
                <p className="wa-muted">
                  {t("Connect a specialist role so {app} has a dedicated default AI.").replace(
                    "{app}",
                    () => appName,
                  )}
                </p>
              </div>

              {pairError && (
                <p className="wa-alert" role="alert">
                  {pairError}
                </p>
              )}

              <div className="wa-specialist-list">
                {specialistOptions.map(({ role, existingProfile, suggestedAlias }) => {
                  const activeProfile = createdByRole[role.id] ?? existingProfile;
                  const roleBusy = pairBusyRoleId === role.id;
                  const controlsDisabled = busy || pending || pairBusyRoleId !== null;
                  return (
                    <div
                      key={role.id}
                      className="wa-specialist-row"
                      data-app-specialist-role={role.id}
                    >
                      <div className="wa-specialist-id">
                        <AgentAvatar slug="custom" look={role.look} size={30} />
                        <div className="wa-specialist-copy">
                          <strong>{role.title}</strong>
                          <small>
                            {activeProfile
                              ? t("Existing active profile: @{alias}").replace(
                                  "{alias}",
                                  () => activeProfile.alias,
                                )
                              : t("Will create @{alias} and bind as default AI").replace(
                                  "{alias}",
                                  () => suggestedAlias,
                                )}
                          </small>
                        </div>
                      </div>
                      <div className="wa-specialist-action">
                        {activeProfile ? (
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            disabled={controlsDisabled}
                            data-app-agent-action="bind-existing"
                            data-role-id={role.id}
                            onClick={() => void handleBindExisting(role, activeProfile)}
                          >
                            {roleBusy
                              ? t("Binding…")
                              : t("Bind existing @{alias}").replace(
                                  "{alias}",
                                  () => activeProfile.alias,
                                )}
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            disabled={controlsDisabled}
                            data-app-agent-action="create-bind"
                            data-role-id={role.id}
                            onClick={() => void handleCreateAndBind(role, suggestedAlias)}
                          >
                            {roleBusy
                              ? t("Adding & binding…")
                              : t("Add & Bind @{alias}").replace(
                                  "{alias}",
                                  () => suggestedAlias,
                                )}
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {snapshot.profiles.size === 0 && (
            <p className="wa-muted">{t("No active agent profiles are available.")}</p>
          )}
          <label className="wa-field">
            <span>{t("Agent profile")}</span>
            <select
              name="profile_id"
              value={value}
              disabled={busy || pending || pairBusyRoleId !== null}
              onChange={(event) => {
                setNotice(null);
                setPairError(null);
                setDraft(event.target.value);
              }}
            >
              <option value="">{t("No default agent")}</option>
              {value && !snapshot.profiles.has(value) && (
                <option value={value} disabled>
                  {t("Profile unavailable")}
                </option>
              )}
              {[...snapshot.profiles].map(([id, name]) => (
                <option key={id} value={id}>
                  {name}
                </option>
              ))}
            </select>
          </label>
          {dirty && <p className="wa-muted">{t("Selection not saved.")}</p>}
          <Button type="submit" variant="primary" loading={pending} disabled={!canSave}>
            {t("Save changes")}
          </Button>
        </form>
      )}
    </section>
  );
}
