import { useLocale } from "../../lib/locale";
import type { TeamMember, WorkspaceAgentProfile } from "../../lib/teamRoster";
import { IconAgents } from "../../ui/icons";
import { memberInitials } from "./ProjectAccessModals";
import type {
  ProjectMemberEntry,
  ProjectMemberRole,
  RecordedVisibility,
} from "./policyContract";

export function roleLabelKey(role: ProjectMemberRole): string {
  if (role === "owner") return "Project Owner";
  if (role === "viewer") return "Viewer";
  return "Member";
}

export type AccessModalState =
  | { kind: "add_member" }
  | { kind: "edit_member"; userId: string }
  | { kind: "add_agent" }
  | { kind: "edit_agent"; agentId: string };

export function ProjectMembersSection({
  visibility,
  teamMembers,
  roster,
  hostedRosterKnown,
  rosterError,
  ungrantedMembersCount,
  lastOwnerProtected,
  agentGrantsSupported,
  agentGrants,
  agentRoster,
  agentRosterKnown,
  agentRosterError,
  ungrantedAgentsCount,
  locked,
  editingLocked,
  onOpenModal,
  onRetryRoster,
  onRetryAgentRoster,
}: {
  visibility: RecordedVisibility;
  teamMembers: readonly ProjectMemberEntry[];
  roster: readonly TeamMember[] | null;
  hostedRosterKnown: boolean;
  rosterError: string | null;
  ungrantedMembersCount: number;
  lastOwnerProtected: boolean;
  agentGrantsSupported: boolean;
  agentGrants: readonly string[];
  agentRoster: readonly WorkspaceAgentProfile[] | null;
  agentRosterKnown: boolean;
  agentRosterError: string | null;
  ungrantedAgentsCount: number;
  locked: boolean;
  editingLocked: boolean;
  onOpenModal: (modal: AccessModalState) => void;
  onRetryRoster: () => void;
  onRetryAgentRoster: () => void;
}) {
  const { t } = useLocale();

  return (
    <>
      <div className="ps-section mt-5">
        <div className="ps-section-head">
          <div>
            <div className="ps-section-title-row">
              <span className="slabel">{t("Project Team")}</span>
              <span className="ps-count-badge">{teamMembers.length}</span>
            </div>
            <p className="mt-1 text-label text-ink-500 m-0">
              {visibility === "private"
                ? t("Explicitly granted workspace members and their project roles.")
                : t("Members with explicit Project Owner or read-only Viewer overrides.")}
            </p>
          </div>
          {!locked && (
            <button
              type="button"
              className="btn btn-sm"
              disabled={editingLocked || !hostedRosterKnown || ungrantedMembersCount === 0}
              onClick={() => onOpenModal({ kind: "add_member" })}
            >
              + {t("Add member")}
            </button>
          )}
        </div>

        <div className="settings-rows" role="list" aria-label={t("Project Team")}>
          {teamMembers.map((entry) => {
            const member = roster?.find((row) => row.userId === entry.userId) ?? null;
            const displayLabel =
              member?.name.trim() || member?.email || entry.userId;
            const subLabel = member?.email || entry.userId;
            return (
              <div
                key={entry.userId}
                className={`ps-entity-row${!locked ? " is-interactive" : ""}`}
                role="listitem"
                tabIndex={!locked ? 0 : undefined}
                aria-label={
                  !locked
                    ? `${t("Edit member access")}: ${displayLabel} (${t(roleLabelKey(entry.role))})`
                    : undefined
                }
                onClick={() => {
                  if (editingLocked) return;
                  onOpenModal({ kind: "edit_member", userId: entry.userId });
                }}
                onKeyDown={(event) => {
                  if (editingLocked) return;
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    onOpenModal({ kind: "edit_member", userId: entry.userId });
                  }
                }}
              >
                <div className="ps-entity-main">
                  <span className="ps-avatar" aria-hidden="true">
                    {memberInitials(displayLabel)}
                  </span>
                  <div className="ps-entity-text">
                    <div className="ps-entity-title">
                      <span className="truncate">{displayLabel}</span>
                      {hostedRosterKnown && !member && (
                        <span className="chip bg-warn/10 text-warn">
                          {t("not a current member")}
                        </span>
                      )}
                    </div>
                    <div className="num text-micro text-ink-500 break-all">
                      {subLabel}
                    </div>
                  </div>
                </div>
                <div className="ps-entity-meta">
                  <span
                    className={`ps-role-pill ${entry.role === "owner" ? "is-owner" : entry.role === "viewer" ? "is-viewer" : ""}`}
                  >
                    {t(roleLabelKey(entry.role))}
                  </span>
                </div>
              </div>
            );
          })}
          {teamMembers.length === 0 && (
            <div className="ps-empty-row">
              {visibility === "private"
                ? t("No additional project members yet — workspace owners can always open it.")
                : t("No project-specific roles assigned — all workspace members can edit.")}
            </div>
          )}
        </div>
        {lastOwnerProtected && !locked && (
          <p className="mt-2 text-label text-ink-500 m-0">
            {t("A project must keep at least one Project Owner.")}
          </p>
        )}
        {rosterError && (
          <p className="mt-2 flex flex-wrap items-center gap-2 text-label text-warn m-0" role="status">
            <span>
              {t("The member roster could not be read, so no member can be resolved to a person. Nothing was added.")}
            </span>
            <button
              type="button"
              className="btn btn-sm"
              onClick={onRetryRoster}
            >
              {t("Retry roster")}
            </button>
          </p>
        )}
      </div>

      {agentGrantsSupported && (
        <div className="ps-section mt-5">
          <div className="ps-section-head">
            <div>
              <div className="ps-section-title-row">
                <span className="slabel">{t("Agent access")}</span>
                {(visibility === "private" || agentGrants.length > 0) && (
                  <span className="ps-count-badge">{agentGrants.length}</span>
                )}
              </div>
              <p className="mt-1 text-label text-ink-500 m-0">
                {visibility === "private"
                  ? t("Only granted workspace agent profiles can view, claim, or review issues here.")
                  : t("All active workspace agent profiles can access workspace-visible projects.")}
              </p>
            </div>
            {!locked && visibility === "private" && (
              <button
                type="button"
                className="btn btn-sm"
                disabled={
                  editingLocked || !agentRosterKnown || ungrantedAgentsCount === 0
                }
                onClick={() => onOpenModal({ kind: "add_agent" })}
              >
                + {t("Add agent")}
              </button>
            )}
          </div>

          {visibility !== "private" && agentGrants.length > 0 && (
            <p className="text-label text-warn m-0">
              {t(
                "Stored agent grants do not restrict access while this project is workspace-visible. Remove any inactive profiles before saving.",
              )}
            </p>
          )}

          {(visibility === "private" || agentGrants.length > 0) && (
            <div className="settings-rows" role="list" aria-label={t("Agent access")}>
              {agentGrants.map((agentId) => {
                const prof =
                  agentRoster?.find((item) => item.id === agentId) ?? null;
                const displayName = prof?.name || agentId;
                const inactive = agentRosterKnown && !prof;
                return (
                  <div
                    key={agentId}
                    className={`ps-entity-row${!locked ? " is-interactive" : ""}`}
                    role="listitem"
                    tabIndex={!locked ? 0 : undefined}
                    aria-label={
                      !locked
                        ? `${t("Agent access details")}: ${displayName}`
                        : undefined
                    }
                    onClick={() => {
                      if (editingLocked) return;
                      onOpenModal({ kind: "edit_agent", agentId });
                    }}
                    onKeyDown={(event) => {
                      if (editingLocked) return;
                      if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        onOpenModal({ kind: "edit_agent", agentId });
                      }
                    }}
                  >
                    <div className="ps-entity-main">
                      <span
                        className={`ps-agent-badge${inactive ? " is-archived" : ""}`}
                        aria-hidden="true"
                      >
                        <IconAgents size={15} />
                      </span>
                      <div className="ps-entity-text">
                        <div className="ps-entity-title">
                          <span className="truncate">{displayName}</span>
                          {inactive && (
                            <span className="chip bg-warn/10 text-warn">
                              {t("not an active profile")}
                            </span>
                          )}
                        </div>
                        <div className="num text-micro text-ink-500 break-all">
                          {agentId}
                        </div>
                      </div>
                    </div>
                    <div className="ps-entity-meta">
                      {prof?.role && (
                        <span className="ps-role-pill">{prof.role}</span>
                      )}
                    </div>
                  </div>
                );
              })}
              {agentGrants.length === 0 && (
                <div className="ps-empty-row">
                  {t(
                    "No agent profiles granted yet — agents cannot open or review this private project.",
                  )}
                </div>
              )}
            </div>
          )}

          {agentRosterError && visibility === "private" && (
            <p className="mt-2 flex flex-wrap items-center gap-2 text-label text-warn m-0" role="status">
              <span>
                {t("The agent profile roster could not be read.")}
              </span>
              <button
                type="button"
                className="btn btn-sm"
                onClick={onRetryAgentRoster}
              >
                {t("Retry agent roster")}
              </button>
            </p>
          )}
        </div>
      )}
    </>
  );
}
