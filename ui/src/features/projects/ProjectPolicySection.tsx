import { useLocale } from "../../lib/locale";
import type { TeamMember, WorkspaceAgentProfile } from "../../lib/teamRoster";
import {
  AddAgentModal,
  AddMemberModal,
  EditAgentModal,
  EditMemberModal,
} from "./ProjectAccessModals";
import {
  ProjectMembersSection,
  roleLabelKey,
  type AccessModalState,
} from "./ProjectMembersSection";
import {
  effectiveMembers,
  type EffectiveProjectRole,
  type PolicyDraft,
  type PolicyView,
  type ProjectMemberRole,
} from "./policyContract";

export function ProjectPolicySection({
  project,
  sharesHeading,
  hosted,
  myRole,
  view,
  draft,
  privateOffered,
  locked,
  editingLocked,
  dirty,
  pendingPrivate,
  policyReadOnlyReason,
  error,
  adding,
  busy,
  handle,
  roster,
  rosterError,
  agentGrantsSupported,
  agentRoster,
  agentRosterError,
  lastOwnerProtected,
  accessModal,
  modalError,
  onEdit,
  onHandleChange,
  onAddNativeGrant,
  onRemoveMember,
  onAddHostedMember,
  onChangeMemberRole,
  onAddHostedAgents,
  onRemoveAgentGrant,
  onOpenModal,
  onCloseModal,
  onRetryRoster,
  onRetryAgentRoster,
  onDiscard,
  onSave,
}: {
  project: string;
  sharesHeading: string;
  hosted: boolean | null;
  myRole: EffectiveProjectRole | null;
  view: PolicyView;
  draft: PolicyDraft;
  privateOffered: boolean;
  locked: boolean;
  editingLocked: boolean;
  dirty: boolean;
  pendingPrivate: boolean;
  policyReadOnlyReason: string | null;
  error: string | null;
  adding: boolean;
  busy: boolean;
  handle: string;
  roster: readonly TeamMember[] | null;
  rosterError: string | null;
  agentGrantsSupported: boolean;
  agentRoster: readonly WorkspaceAgentProfile[] | null;
  agentRosterError: string | null;
  lastOwnerProtected: boolean;
  accessModal: AccessModalState | null;
  modalError: string | null;
  onEdit: (next: Partial<PolicyDraft>) => void;
  onHandleChange: (value: string) => void;
  onAddNativeGrant: () => void;
  onRemoveMember: (userId: string) => void;
  onAddHostedMember: (userId: string, role: ProjectMemberRole) => Promise<boolean>;
  onChangeMemberRole: (userId: string, role: ProjectMemberRole) => void;
  onAddHostedAgents: (agentIds: string[]) => Promise<boolean>;
  onRemoveAgentGrant: (agentId: string) => void;
  onOpenModal: (modal: AccessModalState) => void;
  onCloseModal: (clearError?: boolean) => void;
  onRetryRoster: () => void;
  onRetryAgentRoster: () => void;
  onDiscard: (clearError?: boolean) => void;
  onSave: () => void;
}) {
  const { t } = useLocale();
  const hostedRosterKnown = roster !== null;
  const agentRosterKnown = agentRoster !== null;
  const teamMembers = effectiveMembers(draft);
  const teamMemberIds = new Set(teamMembers.map((entry) => entry.userId));
  const agentGrants = draft.agentGrants ?? [];
  const grantedAgentIds = new Set(agentGrants);
  const workspaceOwners = (roster ?? []).filter((member) => member.role === "owner");
  const ungrantedMembers = (roster ?? []).filter((row) => !teamMemberIds.has(row.userId));
  const ungrantedAgents = (agentRoster ?? []).filter((agent) => !grantedAgentIds.has(agent.id));

  return (
    <>
      <section
        className="project-summary-card max-w-2xl"
        aria-label={sharesHeading}
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <div className="slabel">{sharesHeading}</div>
            {hosted === true && (
              <p className="mt-1 text-label text-ink-400">
                {t("Choose who can open this project and assign Project Owners, Members, or Viewers.")}
              </p>
            )}
          </div>
          {hosted === true && myRole && (
            <span className={`ps-role-pill ${myRole === "owner" || myRole === "workspace_owner" ? "is-owner" : myRole === "viewer" ? "is-viewer" : ""}`}>
              {t(
                myRole === "workspace_owner"
                  ? "Workspace Owner"
                  : roleLabelKey(myRole),
              )}
            </span>
          )}
        </div>

        <div className="mt-4">
          <div className="slabel">{t("Visibility")}</div>
          <div className="ps-visibility-grid mt-2">
            {(["workspace_visible", "private"] as const).map((option) => {
              const on = draft.visibility === option;
              const canChoosePrivate = privateOffered;
              const off = editingLocked;
              return (
                <button
                  key={option}
                  type="button"
                  onClick={() => {
                    if (option === "private" && draft.members !== undefined) {
                      onEdit({
                        visibility: option,
                        grants: draft.members.map((m) => m.userId),
                      });
                    } else {
                      onEdit({ visibility: option });
                    }
                  }}
                  disabled={off}
                  aria-pressed={on}
                  className={`ps-visibility ps-visibility-option${on ? " is-selected" : ""}`}
                >
                  <span className="ps-visibility-head">
                    <span className="text-secondary text-ink-100 font-medium">
                      {t(option === "private" ? "Private" : "Workspace-visible")}
                    </span>
                    <span className="ps-visibility-dot" aria-hidden="true" />
                  </span>
                  <span className="block text-label text-ink-400">
                    {hosted === true
                      ? t(
                          option === "private"
                            ? "Only workspace owners and the project team below can open this project."
                            : "All workspace members can open and edit this project. Assign Project Owners or read-only Viewers below.",
                        )
                      : t(
                          option === "private"
                            ? "Only the people granted below can see it. An owner can still open it without a grant."
                            : "Every current and future member of this workspace can see it. Grants are stored but admit no one.",
                        )}
                    {option === "private" && !canChoosePrivate && (
                      <>
                        {" "}
                        {hosted === true
                          ? t("This workspace refuses a new private policy until end-to-end isolation is proven.")
                          : t("This build cannot record private — the isolation gate has not passed.")}
                        {view.kind === "recorded" &&
                          view.visibility === "private" &&
                          ` ${t("This project already carries a private policy recorded earlier.")}`}
                      </>
                    )}
                  </span>
                </button>
              );
            })}
          </div>
        </div>

        {hosted === true && (
          <div className="ps-owners-note mt-4">
            <span className="text-label text-ink-300">
              {t("Workspace Owners always have full access to all projects.")}
            </span>
            {workspaceOwners.length > 0 && (
              <div className="ps-owner-chips">
                {workspaceOwners.map((owner) => (
                  <span key={owner.userId} className="ps-owner-chip">
                    {owner.name.trim() || owner.email || owner.userId}
                  </span>
                ))}
              </div>
            )}
          </div>
        )}

        {hosted === true ? (
          <ProjectMembersSection
            visibility={draft.visibility}
            teamMembers={teamMembers}
            roster={roster}
            hostedRosterKnown={hostedRosterKnown}
            rosterError={rosterError}
            ungrantedMembersCount={ungrantedMembers.length}
            lastOwnerProtected={lastOwnerProtected}
            agentGrantsSupported={agentGrantsSupported}
            agentGrants={agentGrants}
            agentRoster={agentRoster}
            agentRosterKnown={agentRosterKnown}
            agentRosterError={agentRosterError}
            ungrantedAgentsCount={ungrantedAgents.length}
            locked={locked}
            editingLocked={editingLocked}
            onOpenModal={onOpenModal}
            onRetryRoster={onRetryRoster}
            onRetryAgentRoster={onRetryAgentRoster}
          />
        ) : (
          (draft.visibility === "private" || draft.grants.length > 0) && (
            <div className="mt-5">
              <div className="slabel">{t("Grants")}</div>
              <ul className="mt-2 grid gap-1">
                {draft.grants.map((grant) => (
                  <li key={grant} className="flex items-center gap-2 text-secondary text-ink-200">
                    <span className="num text-micro text-ink-300 break-all">{grant}</span>
                    {!locked && (
                      <button
                        type="button"
                        className="btn btn-ghost ml-auto"
                        disabled={editingLocked}
                        onClick={() => onRemoveMember(grant)}
                      >
                        {t("Remove")}
                      </button>
                    )}
                  </li>
                ))}
                {draft.grants.length === 0 && draft.visibility === "private" && (
                  <li className="text-label text-ink-500">
                    {t("No grants yet — an owner can still open it.")}
                  </li>
                )}
              </ul>

              {!locked && (
                <div className="ps-grant-add mt-2">
                  <input
                    className="field ps-grant-field min-w-0"
                    value={handle}
                    disabled={editingLocked}
                    onChange={(event) => onHandleChange(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        onAddNativeGrant();
                      }
                    }}
                    placeholder="users/alex"
                    aria-label={t("Grant a caller")}
                    spellCheck={false}
                  />
                  <button
                    type="button"
                    className="btn"
                    onClick={onAddNativeGrant}
                    disabled={!handle.trim() || editingLocked}
                  >
                    {t("Add")}
                  </button>
                </div>
              )}
              <p className="mt-2 text-label text-ink-500">
                {t("Accepts operator or users/<handle>. Agents and services cannot be granted access.")}
              </p>
            </div>
          )
        )}

        {hosted !== true && draft.visibility !== "private" && draft.grants.length > 0 && (
          <p className="mt-4 text-label text-warn">
            {t(
              "This project has stored grants. They admit no one while it is workspace-visible; they apply if it becomes private.",
            )}
          </p>
        )}

        {view.kind === "recorded" &&
          view.visibility === "private" &&
          draft.visibility !== "private" && (
            <p className="mt-4 text-label text-warn">
              {t(
                "This project is private today. Saving workspace-visible lets every member of this workspace see and edit it unless marked Viewer below.",
              )}
            </p>
          )}

        {pendingPrivate && dirty && !locked && (
          <p className="mt-4 text-label text-warn">
            {hosted === true
              ? t("These changes would record a new private policy, which this workspace refuses until isolation is proven. Save stays off rather than sending a write the server would reject.")
              : t("These changes would record private, which this build refuses — the isolation gate has not passed. Save stays off rather than sending a write the tracker would reject.")}
          </p>
        )}
        {policyReadOnlyReason && (
          <p className="mt-4 text-label text-ink-400">{policyReadOnlyReason}</p>
        )}
        {error && (
          <p className="mt-3 text-secondary text-fail" role="alert">
            {error}
          </p>
        )}
        {!locked && hosted === true && dirty && (
          <div className="prw-savebar mt-4" role="region" aria-label={t("Unsaved policy changes")}>
            <span className="text-label text-ink-100 font-medium">
              {t("Unsaved policy changes")}
            </span>
            <div className="prw-savebar-actions">
              <button
                type="button"
                className="btn btn-sm btn-ghost"
                onClick={() => onDiscard(true)}
                disabled={adding || busy}
              >
                {t("Discard")}
              </button>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={onSave}
                disabled={!dirty || adding || busy || pendingPrivate || hosted === null}
              >
                {busy ? t("Saving…") : t("Save policy")}
              </button>
            </div>
          </div>
        )}
        {!locked && hosted !== true && (
          <div className="mt-4 flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="btn btn-primary"
              onClick={onSave}
              disabled={!dirty || adding || busy || pendingPrivate || hosted === null}
            >
              {busy ? t("Saving…") : t("Save policy")}
            </button>
            {dirty && !busy && (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => onDiscard()}
                disabled={adding}
              >
                {t("Discard")}
              </button>
            )}
          </div>
        )}
      </section>

      {hosted === true && !locked && accessModal?.kind === "add_member" && (
        <AddMemberModal
          roster={roster ?? []}
          existingIds={teamMemberIds}
          busy={adding || busy}
          error={modalError}
          onAdd={onAddHostedMember}
          onClose={() => onCloseModal(true)}
        />
      )}
      {hosted === true &&
        !locked &&
        accessModal?.kind === "edit_member" &&
        (() => {
          const target = teamMembers.find((entry) => entry.userId === accessModal.userId);
          if (!target) return null;
          const match = roster?.find((row) => row.userId === target.userId) ?? null;
          return (
            <EditMemberModal
              member={target}
              rosterMatch={match}
              rosterKnown={hostedRosterKnown}
              lastOwnerProtected={lastOwnerProtected}
              busy={adding || busy}
              onSaveRole={onChangeMemberRole}
              onRemove={onRemoveMember}
              onClose={() => onCloseModal()}
            />
          );
        })()}
      {hosted === true && !locked && accessModal?.kind === "add_agent" && (
        <AddAgentModal
          agents={agentRoster ?? []}
          grantedIds={grantedAgentIds}
          busy={adding || busy}
          error={modalError}
          onGrant={onAddHostedAgents}
          onClose={() => onCloseModal(true)}
        />
      )}
      {hosted === true &&
        !locked &&
        accessModal?.kind === "edit_agent" && (
          <EditAgentModal
            project={project}
            agentId={accessModal.agentId}
            profile={agentRoster?.find((item) => item.id === accessModal.agentId) ?? null}
            rosterKnown={agentRosterKnown}
            busy={adding || busy}
            onRemove={onRemoveAgentGrant}
            onClose={() => onCloseModal()}
          />
        )}
    </>
  );
}
