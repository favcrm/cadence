import { useEffect, useState } from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { privateReadsAllowed } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import type { AgentRole } from "../../lib/types";
import AgentAvatar from "../agents/AgentAvatar";
import {
  errorMessage,
  matchSpecialistOptions,
  type SpecialistMatchOption,
} from "../agents/recommendedAppsSetup";
import { workspaceApps } from "../workspace-apps/workspaceApps";

/** Generic post-install companion card offering 1-click pairing of matching
 *  workspace AI specialists after a fresh catalog app install completes. */
export default function PostInstallSpecialistCard({
  installId,
  appKeys,
  appTitle,
  operator,
  onPaired,
}: {
  installId: string;
  appKeys: readonly string[];
  appTitle: string;
  operator: boolean;
  onPaired?: (alias: string) => void;
}) {
  const t = useTranslate();
  const [options, setOptions] = useState<SpecialistMatchOption[] | null>(null);
  const [createdByRole, setCreatedByRole] = useState<
    Record<string, { id: string; alias: string }>
  >({});
  const [busyRoleId, setBusyRoleId] = useState<string | null>(null);
  const [boundRole, setBoundRole] = useState<{ roleId: string; alias: string } | null>(null);
  const [skipped, setSkipped] = useState(false);
  const [rowErrors, setRowErrors] = useState<Record<string, string>>({});

  const appKeyToken = appKeys.filter(Boolean).join("\0");

  useEffect(() => {
    if (!operator || !privateReadsAllowed() || !appKeyToken) {
      setOptions(null);
      return;
    }
    const keys = appKeyToken.split("\0");
    const controller = new AbortController();
    setOptions(null);
    setCreatedByRole({});
    setBoundRole(null);
    setSkipped(false);
    setRowErrors({});

    void (async () => {
      try {
        const [rolesPayload, profileSummaries, appAgentSelection, agentsPayload] =
          await Promise.all([
            api.agentRoles(),
            workspaceApps.activeAgentProfileSummaries(controller.signal),
            workspaceApps.appAgent(installId, controller.signal),
            api.agents().catch(() => null),
          ]);
        if (controller.signal.aborted) return;

        // Only offer pairing when no active default agent is bound yet.
        if (appAgentSelection.agent && !appAgentSelection.stale) {
          setOptions([]);
          return;
        }

        const computed = matchSpecialistOptions(
          rolesPayload.roles,
          profileSummaries,
          keys,
          [
            ...(agentsPayload?.agents ?? []).map((agent) => agent.alias),
            ...(agentsPayload?.profiles ?? []).map((profile) => profile.alias),
          ],
        );
        setOptions(computed);
      } catch {
        if (!controller.signal.aborted) {
          setOptions([]);
        }
      }
    })();

    return () => controller.abort();
  }, [installId, operator, appKeyToken]);

  if (!options || options.length === 0) return null;

  if (skipped && !boundRole) {
    return (
      <p className="pub-note" role="status" data-pair-dismissed="true">
        {t(
          "{title} stays in Human-only mode. You can bind an AI specialist anytime in Manage.",
        ).replace("{title}", () => appTitle)}
      </p>
    );
  }

  const bindProfile = async (roleId: string, profile: { id: string; alias: string }) => {
    const current = await workspaceApps.appAgent(installId);
    let boundAlias = profile.alias;
    if (!current.agent || current.stale) {
      const updated = await workspaceApps.setAppAgent(installId, current, profile.id);
      boundAlias = updated.agent?.name ?? profile.alias;
    } else {
      boundAlias = current.agent.name;
    }
    setBoundRole({ roleId, alias: boundAlias });
    onPaired?.(boundAlias);
  };

  const handleBindExisting = async (
    role: AgentRole,
    existing: { id: string; alias: string },
  ) => {
    setBusyRoleId(role.id);
    setRowErrors((prev) => {
      const next = { ...prev };
      delete next[role.id];
      return next;
    });
    try {
      await bindProfile(role.id, existing);
    } catch (error) {
      setRowErrors((prev) => ({
        ...prev,
        [role.id]: t("Could not bind @{alias} as default AI: {reason}.")
          .replace("{alias}", () => existing.alias)
          .replace("{reason}", () => errorMessage(error)),
      }));
    } finally {
      setBusyRoleId(null);
    }
  };

  const handleCreateAndBind = async (role: AgentRole, aliasToCreate: string) => {
    setBusyRoleId(role.id);
    setRowErrors((prev) => {
      const next = { ...prev };
      delete next[role.id];
      return next;
    });
    let created: { id: string; alias: string } | null = null;
    try {
      const { profile } = await api.createAgentProfile({
        alias: aliasToCreate,
        catalogue: role.id,
      });
      created = { id: profile.id, alias: profile.alias };
      setCreatedByRole((prev) => ({ ...prev, [role.id]: created! }));
      void resources.agents.refresh();
      await bindProfile(role.id, created);
    } catch (error) {
      const reason = errorMessage(error);
      setRowErrors((prev) => ({
        ...prev,
        [role.id]: created
          ? t("Added @{alias}, but could not bind it as default AI: {reason}.")
              .replace("{alias}", () => created!.alias)
              .replace("{reason}", () => reason)
          : t("Could not add @{alias}: {reason}.")
              .replace("{alias}", () => aliasToCreate)
              .replace("{reason}", () => reason),
      }));
    } finally {
      setBusyRoleId(null);
    }
  };

  return (
    <section className="pub-specialist-pair" data-post-install-pair={installId}>
      <div className="pub-specialist-pair-head">
        <strong>{t("Pair an AI Specialist")}</strong>
        <span>
          {boundRole
            ? t("Default AI set to @{alias}.").replace("{alias}", () => boundRole.alias)
            : t("Optionally connect a specialist to handle {title} automatically.").replace(
                "{title}",
                () => appTitle,
              )}
        </span>
      </div>

      <div className="pub-specialist-list">
        {options.map(({ role, existingProfile, suggestedAlias }) => {
          const activeProfile = createdByRole[role.id] ?? existingProfile;
          const isBoundHere = boundRole?.roleId === role.id;
          const isAnyBound = boundRole !== null;
          const busy = busyRoleId === role.id;
          const rowError = rowErrors[role.id];

          return (
            <div
              key={role.id}
              className={`pub-specialist-row${isBoundHere ? " is-bound" : ""}`}
              data-specialist-role={role.id}
            >
              <div className="pub-specialist-id">
                <AgentAvatar slug="custom" look={role.look} size={34} active={isBoundHere} />
                <div className="pub-specialist-copy">
                  <strong>{role.title}</strong>
                  <small>
                    {isBoundHere
                      ? t("@{alias} bound as default AI").replace(
                          "{alias}",
                          () => boundRole.alias,
                        )
                      : activeProfile
                        ? t("Existing active profile: @{alias}").replace(
                            "{alias}",
                            () => activeProfile.alias,
                          )
                        : t("Will create @{alias} and bind as default AI").replace(
                            "{alias}",
                            () => suggestedAlias,
                          )}
                  </small>
                  {rowError ? (
                    <small className="pub-specialist-error text-fail" role="alert">
                      {rowError}
                    </small>
                  ) : null}
                </div>
              </div>

              <div className="pub-specialist-action">
                {isBoundHere ? (
                  <span className="pub-specialist-bound-badge">{t("Bound ✓")}</span>
                ) : !isAnyBound ? (
                  activeProfile ? (
                    <button
                      type="button"
                      className="btn btn-sm btn-primary"
                      disabled={busyRoleId !== null}
                      data-pair-action="bind-existing"
                      data-pair-role={role.id}
                      onClick={() => void handleBindExisting(role, activeProfile)}
                    >
                      {busy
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
                      disabled={busyRoleId !== null}
                      data-pair-action="create-bind"
                      data-pair-role={role.id}
                      onClick={() => void handleCreateAndBind(role, suggestedAlias)}
                    >
                      {busy
                        ? t("Adding & binding…")
                        : t("Add & Bind @{alias}").replace(
                            "{alias}",
                            () => suggestedAlias,
                          )}
                    </button>
                  )
                ) : null}
              </div>
            </div>
          );
        })}
      </div>

      {!boundRole ? (
        <div className="pub-specialist-skip">
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            data-pair-skip="true"
            disabled={busyRoleId !== null}
            onClick={() => setSkipped(true)}
          >
            {t("Skip — use without AI specialist")}
          </button>
        </div>
      ) : null}
    </section>
  );
}
