import { useEffect, useMemo, useRef, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  CheckListIcon,
  SlidersHorizontalIcon,
  UserMultiple02Icon,
} from "@hugeicons/core-free-icons";
import { api } from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import type { ProjectSettingsTab } from "../../lib/router";
import type { Project, ProjectLifecycle } from "../../lib/types";
import { privateSessionGeneration } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import { useMaybeResource, useQuery } from "../../lib/useResource";
import { useLocale } from "../../lib/locale";
import {
  readTeamMembers,
  readWorkspaceAgents,
  type TeamMember,
  type WorkspaceAgentProfile,
} from "../../lib/teamRoster";
import { objectField } from "../../lib/wire";
import { ResourceGate, StaleChip } from "../../ui/ResourceStatus";
import "../settings/settings-layout.css";
import { ProjectDetailsCard } from "./ProjectDetailsCard";
import {
  ProjectLifecycleSection,
  type LifecycleState,
} from "./ProjectLifecycleSection";
import type { AccessModalState } from "./ProjectMembersSection";
import { ProjectPolicySection } from "./ProjectPolicySection";
import { ProjectReviewWorkflow } from "./ProjectReviewWorkflow";
import { projectDisplayName } from "./projectCreate";
import { cliCommand, type PolicyDraft } from "./policyView";
import {
  draftDirty,
  draftOf,
  effectiveMembers,
  nativeGrant,
  policyCapabilities,
  policyMyRole,
  policyWrite,
  privateRefused,
  readPolicy,
  sameStringSet,
  type PolicyView,
  type ProjectMemberEntry,
  type ProjectMemberRole,
} from "./policyContract";

type Draft = PolicyDraft;

/**
 * A project's access policy, team roles, details, and archive lifecycle
 * (CAD-1950, CAD-2255, CAD-2872, CAD-2884).
 *
 * Supports both native boards (`{visibility, members}` in `project.yaml`) and
 * hosted boards (`{visibility, grants, members, my_role, capabilities,
 * private_available, revision}`). When hosted capabilities are present, Project
 * Owners as well as Workspace Owners can manage Project Team, Details, and
 * Archive lifecycle, while Viewers see a read-only view.
 */
function sameMemberSet(
  left: readonly ProjectMemberEntry[],
  right: readonly ProjectMemberEntry[],
): boolean {
  if (left.length !== right.length) return false;
  const map = new Map(left.map((item) => [item.userId, item.role]));
  return right.every((item) => map.get(item.userId) === item.role);
}

export default function ProjectSettings({
  project,
  projectInfo,
  block,
  sessionBlock,
  archived,
  hosted,
  tab,
  onSelectTab,
  onToast,
  onLifecycleChange,
}: {
  project: string;
  projectInfo?: Project | null;
  /** Operator/policy block for legacy servers without per-project capabilities. */
  block: string | null;
  /** Session-level write block (signed-out / read-only board), distinct from operator-only check. */
  sessionBlock?: string | null;
  /** True when the viewed project is already known to be archived. */
  archived?: boolean;
  /** The board's own claim from `/api/meta`; null when it has not answered. */
  hosted: boolean | null;
  tab?: ProjectSettingsTab;
  onSelectTab?: (tab: ProjectSettingsTab) => void;
  onToast: (text: string) => void;
  onLifecycleChange?: (lifecycle: ProjectLifecycle) => void;
}) {
  const { t } = useLocale();
  const [activeTab, setActiveTab] = useState<ProjectSettingsTab>(tab ?? "general");
  useEffect(() => {
    if (tab !== undefined) setActiveTab(tab);
  }, [tab]);
  const selectTab = (next: ProjectSettingsTab) => {
    setActiveTab(next);
    onSelectTab?.(next);
  };
  const [resolvedProject, setResolvedProject] = useState<Project | null>(projectInfo ?? null);
  useEffect(() => {
    setResolvedProject(projectInfo ?? null);
  }, [project, projectInfo]);
  const resource = resources.projectPolicy(project);
  const state = useQuery(resource);
  const [edits, setEdits] = useState<Draft | null>(null);
  const [handle, setHandle] = useState("");
  const [busy, setBusy] = useState(false);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [modalError, setModalError] = useState<string | null>(null);
  const [accessModal, setAccessModal] = useState<AccessModalState | null>(null);
  const [roster, setRoster] = useState<TeamMember[] | null>(null);
  const [rosterError, setRosterError] = useState<string | null>(null);
  const [rosterAttempt, setRosterAttempt] = useState(0);
  const [agentRoster, setAgentRoster] = useState<WorkspaceAgentProfile[] | null>(null);
  const [agentRosterError, setAgentRosterError] = useState<string | null>(null);
  const [agentRosterAttempt, setAgentRosterAttempt] = useState(0);
  const [lifecycle, setLifecycle] = useState<LifecycleState>({ kind: "loading" });
  const [lifecycleAttempt, setLifecycleAttempt] = useState(0);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [confirmInput, setConfirmInput] = useState("");
  const [lifecycleBusy, setLifecycleBusy] = useState(false);
  const [lifecycleError, setLifecycleError] = useState<string | null>(null);

  const view: PolicyView = useMemo(
    () => readPolicy(state.data, hosted),
    [state.data, hosted],
  );
  const version = view.kind === "recorded" ? view.revision : -1;
  const effectiveTab: ProjectSettingsTab =
    hosted !== true && activeTab === "review" ? "general" : activeTab;
  // Only an active project's archive warning needs a count. An unavailable
  // lifecycle, the Restore form, and other tabs must not keep a list alive.
  const needsCount = effectiveTab === "general" && lifecycle.kind === "ready" &&
    lifecycle.data.project === project && !lifecycle.data.archived && !archived;
  const archiveWork = useMemo(() => needsCount ? resources.projectIssues(project) : null, [needsCount, project]);
  const work = useMaybeResource(archiveWork);
  useEffect(() => { void archiveWork?.revalidate(); }, [archiveWork]);
  const retryWork = () => void archiveWork?.refresh();
  const openIssuesCount = useMemo(() => work?.data?.reduce((count, card) =>
    card.project === project && !card.container && card.status !== "done" && card.status !== "dropped"
      ? count + 1 : count, 0), [work?.data, project]);
  const workUnavailable = openIssuesCount === undefined || work?.status === "stale";
  const agentGrantsSupported =
    hosted === true &&
    (view.kind === "recorded"
      ? view.agentGrants !== undefined
      : view.kind === "not_stored" &&
        (view.agentGrants !== undefined || view.privateOffered === true));

  // A new payload is a new baseline: pending edits belong to the revision they
  // were made against, not to whatever landed afterwards. The error stays —
  // it is what explains why the baseline moved under a refused save.
  useEffect(() => {
    setEdits(null);
  }, [project, version, view.kind]);
  useEffect(() => {
    setError(null);
    setModalError(null);
    setAccessModal(null);
    setHandle("");
    setAdding(false);
    setBusy(false);
    setConfirmOpen(false);
    setConfirmInput("");
    setLifecycleBusy(false);
    setLifecycleError(null);
  }, [project]);

  useEffect(() => {
    let active = true;
    setLifecycle({ kind: "loading" });
    setLifecycleError(null);
    api
      .projectLifecycle(project)
      .then((data) => {
        if (!active) return;
        setLifecycle({ kind: "ready", data });
      })
      .catch((e: unknown) => {
        if (!active) return;
        if (
          e instanceof ApiError &&
          (e.status === 403 || e.status === 404 || e.status === 501)
        ) {
          setLifecycle({ kind: "unsupported" });
          return;
        }
        setLifecycle({
          kind: "error",
          message: e instanceof Error ? e.message : "Could not read project lifecycle",
        });
      });
    return () => {
      active = false;
    };
  }, [project, lifecycleAttempt]);

  // The hosted roster is the only source of verified member subject ids.
  useEffect(() => {
    if (hosted !== true) {
      setRoster(null);
      setRosterError(null);
      return;
    }
    const abort = new AbortController();
    setRosterError(null);
    readTeamMembers(abort.signal)
      .then((rows) => {
        if (abort.signal.aborted) return;
        setRoster(rows);
        setRosterError(null);
      })
      .catch((e: unknown) => {
        if (abort.signal.aborted) return;
        setRoster(null);
        setRosterError(e instanceof Error ? e.message : "the member roster could not be read");
      });
    return () => abort.abort();
  }, [hosted, project, rosterAttempt]);

  // Active workspace agent profiles for hosted agent_grants management.
  useEffect(() => {
    if (!agentGrantsSupported || effectiveTab !== "team") {
      if (hosted !== true) {
        setAgentRoster(null);
        setAgentRosterError(null);
      }
      return;
    }
    const abort = new AbortController();
    setAgentRosterError(null);
    readWorkspaceAgents(abort.signal)
      .then((rows) => {
        if (abort.signal.aborted) return;
        setAgentRoster(rows);
        setAgentRosterError(null);
      })
      .catch((e: unknown) => {
        if (abort.signal.aborted) return;
        setAgentRoster(null);
        setAgentRosterError(
          e instanceof Error ? e.message : "the agent profile roster could not be read",
        );
      });
    return () => abort.abort();
  }, [agentGrantsSupported, effectiveTab, hosted, project, agentRosterAttempt]);

  // While the store has no answer yet, ResourceGate owns the screen: an
  // "unreadable" judgement here would blame the board for a request in flight.
  const hasAnswer = state.data !== null;
  const base = draftOf(view);
  const draft = edits ?? base;
  const dirty = draftDirty(view, draft);
  const isArchived =
    archived === true || (lifecycle.kind === "ready" && lifecycle.data.archived);

  const caps = hosted === true ? policyCapabilities(view) : null;
  const myRole = hosted === true ? policyMyRole(view) : null;
  const effectiveSessionBlock = sessionBlock ?? null;
  const manageBlock =
    caps !== null
      ? (effectiveSessionBlock ??
        (caps.can_manage
          ? null
          : myRole === "viewer"
            ? t("You have read-only Viewer access to this project.")
            : t("Only a workspace owner or Project Owner can change project settings.")))
      : block;

  const lifecycleLocked =
    caps !== null ? effectiveSessionBlock !== null || !caps.can_archive : block !== null;
  const lifecycleReadOnlyReason =
    caps !== null
      ? (effectiveSessionBlock ?? (!caps.can_archive ? manageBlock : null))
      : block;

  const policyReadOnlyReason =
    manageBlock ??
    (isArchived
      ? t("This project is archived. Restore it before changing its access policy.")
      : null);
  const locked = policyReadOnlyReason !== null;
  const unreadable = view.kind === "unreadable";
  const privateOffered =
    view.kind === "recorded" || view.kind === "absent" || view.kind === "not_stored"
      ? view.privateOffered === true
      : false;
  const pendingPrivate = privateRefused(view, draft, hosted === true);
  const teamMembers = draft ? effectiveMembers(draft) : [];
  const ownerCount = teamMembers.filter((entry) => entry.role === "owner").length;
  const lastOwnerProtected = myRole === "owner" && ownerCount <= 1;

  function edit(next: Partial<Draft>) {
    if (!draft || adding || busy || locked) return;
    setEdits({ ...draft, ...next });
  }

  const editingLocked = adding || busy || locked;

  // The last rendered draft, so a grant resolved by a roster read can prove
  // the list it is about to change is still the list on screen.
  const draftRef = useRef<Draft | null>(null);
  draftRef.current = draft;
  const projectRef = useRef({ key: project, epoch: 0 });
  if (projectRef.current.key !== project)
    projectRef.current = { key: project, epoch: projectRef.current.epoch + 1 };
  useEffect(() => () => { projectRef.current.epoch += 1; }, []);

  async function addHostedMember(userId: string, role: ProjectMemberRole): Promise<boolean> {
    if (!draft || locked || adding || busy || hosted !== true) return false;
    const id = userId.trim();
    if (!id) return false;
    const basis = JSON.stringify(draft);
    const epoch = projectRef.current.epoch;
    const generation = privateSessionGeneration();
    const current = () =>
      projectRef.current.epoch === epoch && privateSessionGeneration() === generation;
    setAdding(true);
    setError(null);
    setModalError(null);
    try {
      // Membership is re-proved now, not taken from the mount: a removed
      // member's id must not be written into the policy by a stale page.
      const fresh = await readTeamMembers();
      if (!current()) return false;
      setRoster(fresh);
      setRosterError(null);
      if (!fresh.some((row) => row.userId === id)) {
        setModalError(t("That id is not a member of this workspace. Nothing was added."));
        return false;
      }
      if (JSON.stringify(draftRef.current) !== basis) {
        setModalError(
          t("The policy changed while the member list was re-read. Nothing was added — review the list again."),
        );
        return false;
      }
      const nextGrants = draft.grants.includes(id) ? draft.grants : [...draft.grants, id];
      if (draft.members !== undefined || role !== "member") {
        const baseMembers = effectiveMembers(draft).filter((entry) => entry.userId !== id);
        const nextMembers = [...baseMembers, { userId: id, role }];
        edit({ grants: nextGrants, members: nextMembers });
      } else {
        edit({ grants: nextGrants });
      }
      return true;
    } catch (e) {
      if (!current()) return false;
      setRoster(null);
      setRosterError(e instanceof Error ? e.message : "the member roster could not be read");
      setModalError(t("The member roster could not be re-read, so the grant was not added."));
      return false;
    } finally {
      if (current()) setAdding(false);
    }
  }

  async function addHostedAgents(agentIds: string[]): Promise<boolean> {
    if (!draft || locked || adding || busy || hosted !== true || agentIds.length === 0) return false;
    const basis = JSON.stringify(draft);
    const epoch = projectRef.current.epoch;
    const generation = privateSessionGeneration();
    const current = () =>
      projectRef.current.epoch === epoch && privateSessionGeneration() === generation;
    setAdding(true);
    setError(null);
    setModalError(null);
    try {
      const fresh = await readWorkspaceAgents();
      if (!current()) return false;
      setAgentRoster(fresh);
      setAgentRosterError(null);
      const activeIds = new Set(fresh.map((agent) => agent.id));
      if (agentIds.some((id) => !activeIds.has(id))) {
        setModalError(t("One or more selected agent profiles are no longer active. Nothing was added."));
        return false;
      }
      if (JSON.stringify(draftRef.current) !== basis) {
        setModalError(
          t("The policy changed while the agent roster was re-read. Nothing was added — review the list again."),
        );
        return false;
      }
      const nextAgentGrants = [...(draft.agentGrants ?? [])];
      for (const id of agentIds) {
        if (!nextAgentGrants.includes(id)) nextAgentGrants.push(id);
      }
      edit({ agentGrants: nextAgentGrants });
      return true;
    } catch (e) {
      if (!current()) return false;
      setAgentRoster(null);
      setAgentRosterError(
        e instanceof Error ? e.message : "the agent profile roster could not be read",
      );
      setModalError(t("The agent profile roster could not be re-read, so no agent access was added."));
      return false;
    } finally {
      if (current()) setAdding(false);
    }
  }

  function removeAgentGrant(agentId: string) {
    if (!draft || editingLocked) return;
    edit({ agentGrants: (draft.agentGrants ?? []).filter((id) => id !== agentId) });
  }

  async function addNativeGrant() {
    if (!draft || locked || adding || busy) return;
    const value = nativeGrant(handle);
    if (!value) {
      setError(t("A native grant is `operator` or `users/<handle>`. Nothing was added."));
      return;
    }
    if (draft.grants.includes(value)) {
      setError(t("That grant is already on the list."));
      return;
    }
    setError(null);
    setHandle("");
    edit({ grants: [...draft.grants, value] });
  }

  function changeMemberRole(userId: string, role: ProjectMemberRole) {
    if (!draft || editingLocked) return;
    if (lastOwnerProtected && role !== "owner") {
      const target = effectiveMembers(draft).find((entry) => entry.userId === userId);
      if (target?.role === "owner") return;
    }
    const baseMembers = effectiveMembers(draft);
    const exists = baseMembers.some((entry) => entry.userId === userId);
    const nextMembers = exists
      ? baseMembers.map((entry) => (entry.userId === userId ? { ...entry, role } : entry))
      : [...baseMembers, { userId, role }];
    const nextGrants =
      draft.visibility === "private"
        ? nextMembers.map((entry) => entry.userId)
        : draft.grants;
    edit({ grants: nextGrants, members: nextMembers });
  }

  function removeMember(userId: string) {
    if (!draft || editingLocked) return;
    const baseMembers = effectiveMembers(draft);
    const target = baseMembers.find((entry) => entry.userId === userId);
    if (lastOwnerProtected && target?.role === "owner") return;
    const nextGrants = draft.grants.filter((item) => item !== userId);
    if (draft.members !== undefined) {
      edit({
        grants: nextGrants,
        members: baseMembers.filter((entry) => entry.userId !== userId),
      });
    } else {
      edit({ grants: nextGrants });
    }
  }

  async function save() {
    if (!draft || locked || adding || busy || unreadable || hosted === null) return;
    const write = policyWrite(view, draft, hosted);
    if (!write) {
      setError(t("The policy cannot be saved from this read — reload the page and try again."));
      return;
    }
    if (privateRefused(view, draft, hosted)) {
      setError(
        hosted
          ? t("This board refuses a new private policy while end-to-end isolation is unproven. Nothing was saved.")
          : t("This build refuses private until the isolation gate has passed. Nothing was saved."),
      );
      return;
    }
    const epoch = projectRef.current.epoch;
    const generation = privateSessionGeneration();
    const current = () => projectRef.current.epoch === epoch && privateSessionGeneration() === generation;
    setBusy(true);
    setError(null);
    try {
      const wrote =
        write.contract === "native"
          ? await api.setProjectPolicyNative(project, {
              visibility: write.visibility,
              members: write.members,
            })
          : await api.setProjectPolicyHosted(project, {
              visibility: write.visibility,
              grants: write.grants,
              ...(write.members !== undefined ? { members: write.members } : {}),
              ...(write.agent_grants !== undefined ? { agent_grants: write.agent_grants } : {}),
              if_rev: write.if_rev,
            });
      if (!current()) return;
      // A write's answer is its receipt. Anything this reader cannot prove is
      // not a save: the page keeps saying the record is unread and refreshes.
      const receipt = objectField(wrote);
      const raw =
        write.contract === "native"
          ? {
              // The response's `policy` is the committed record; the gate
              // capability is the one this read already carried.
              recorded: true,
              policy: receipt && "policy" in receipt ? receipt.policy : null,
              private_available: view.kind === "recorded" || view.kind === "absent" ? view.privateOffered : false,
            }
          : wrote;
      const committed = readPolicy(raw, write.contract === "hosted");
      if (committed.kind !== "recorded" || committed.visibility !== draft.visibility) {
        throw new Error("The board answered without a matching policy receipt.");
      }
      if (write.contract === "hosted" && write.members !== undefined) {
        const committedMembers =
          committed.members ?? committed.grants.map((userId) => ({ userId, role: "member" as const }));
        if (!sameMemberSet(committedMembers, write.members)) {
          throw new Error("The board answered without a matching policy receipt.");
        }
      } else if (
        committed.grants.length !== draft.grants.length ||
        committed.grants.some((grant) => !draft.grants.includes(grant))
      ) {
        throw new Error("The board answered without a matching policy receipt.");
      }
      if (
        write.contract === "hosted" &&
        write.agent_grants !== undefined &&
        !sameStringSet(committed.agentGrants ?? [], write.agent_grants)
      ) {
        throw new Error("The board answered without a matching policy receipt.");
      }
      resource.write(() => raw);
      setEdits(null);
      onToast(
        write.contract === "hosted"
          ? write.members !== undefined
            ? t("Project access saved.")
            : t("Project policy saved. Stored grants still admit no one unless it is private.")
          : t("Project policy saved."),
      );
      void resource.refresh();
    } catch (e) {
      if (!current()) return;
      const detail =
        e instanceof ApiError
          ? e.code === "revision_conflict"
            ? t("The policy changed since this page read it. Nothing was saved — the current record is being reloaded.")
            : e.code === "private_unavailable"
              ? t("This board refuses a new private policy while end-to-end isolation is unproven. Nothing was saved.")
              : e.code === "last_owner_required"
                ? t("A project must keep at least one Project Owner.")
                : e.message
          : e instanceof Error
            ? e.message
            : t("The policy could not be saved.");
      setError(detail);
      void resource.refresh();
    } finally {
      if (current()) setBusy(false);
    }
  }

  const sharesHeading = hosted === true ? t("Project Team & Access") : t("Project access");
  const detailsReadOnlyReason =
    caps !== null
      ? (effectiveSessionBlock ??
        (!caps.can_edit_details ? manageBlock : null) ??
        (isArchived ? t("This project is archived. Restore it before editing its details.") : null))
      : (block ??
        (isArchived ? t("This project is archived. Restore it before editing its details.") : null));
  const displayName = projectDisplayName(resolvedProject ?? projectInfo ?? { key: project });
  const line = (icon: typeof SlidersHorizontalIcon) => (
    <HugeiconsIcon icon={icon} size={16} strokeWidth={1.7} aria-hidden="true" />
  );
  const navItems: Array<{
    id: ProjectSettingsTab;
    label: string;
    icon: typeof SlidersHorizontalIcon;
  }> = [
    { id: "general", label: t("General"), icon: SlidersHorizontalIcon },
    ...(hosted === true
      ? [{ id: "review" as const, label: t("Review & Delivery"), icon: CheckListIcon }]
      : []),
    {
      id: "team",
      label: hosted === true ? t("Team & Access") : t("Project access"),
      icon: UserMultiple02Icon,
    },
  ];

  return (
    <main className="ps-settings-shell px-4 lg:px-8 pt-5 pb-8 min-w-0">
      <h1 className="sr-only">{displayName}</h1>
      <div className="settings-layout ps-settings-layout">
        <nav className="settings-subnav" aria-label={t("Project settings sections")}>
          <div className="settings-subnav-group">
            {navItems.map((item) => (
              <button
                key={item.id}
                type="button"
                className="navlink"
                aria-current={effectiveTab === item.id ? "page" : undefined}
                onClick={() => selectTab(item.id)}
              >
                <span className="settings-subnav-icon" aria-hidden="true">
                  {line(item.icon)}
                </span>
                {item.label}
              </button>
            ))}
          </div>
        </nav>
        <div className="settings-content">
          {effectiveTab === "general" && hosted === true && (
            <ProjectDetailsCard
              projectKey={project}
              projectInfo={projectInfo}
              readOnlyReason={detailsReadOnlyReason}
              onProjectResolved={setResolvedProject}
              onToast={onToast}
            />
          )}
          {effectiveTab === "general" &&
            hosted !== true &&
            lifecycle.kind !== "ready" &&
            lifecycle.kind !== "error" && (
              <section className="project-summary-card max-w-2xl" aria-label={t("General")}>
                <div className="slabel">{t("Project details")}</div>
                <p className="mt-2 text-secondary text-ink-300 m-0">
                  {displayName} ({resolvedProject?.prefix ?? projectInfo?.prefix ?? project})
                </p>
                <p className="mt-1 text-label text-ink-500 m-0">
                  {t("Manage workspace visibility and member grants under Project access.")}
                </p>
              </section>
            )}
          {effectiveTab === "review" && hosted === true && (
            <ProjectReviewWorkflow
              project={project}
              preset={resolvedProject?.preset ?? projectInfo?.preset}
              archived={isArchived}
              sessionBlock={effectiveSessionBlock}
              projectPolicy={view}
              onOpenTeamAccess={() => selectTab("team")}
              onToast={onToast}
            />
          )}
          {effectiveTab === "team" && (
            <>
              <ResourceGate
                state={state}
                loading={t("Reading the project policy…")}
                failed={t("The project policy could not be loaded")}
                onRetry={() => void resource.refresh()}
              />
              <StaleChip state={state} />

              {!hasAnswer ? null : unreadable ? (
        <section className="project-summary-card max-w-2xl" role="alert">
          <div className="slabel">{sharesHeading}</div>
          <p className="mt-2 text-secondary text-fail">
            {t("This board answered with a policy shape this page cannot prove, so no visibility or grant is shown or offered.")}
            {hosted === null && ` ${t("It also did not say whether it is hosted.")}`}
          </p>
          <p className="mt-2 text-label text-ink-500">
            {view.kind === "unreadable" ? view.reason : ""}
          </p>
          <button type="button" className="btn mt-3" onClick={() => void resource.refresh()}>
            {t("Read again")}
          </button>
        </section>
      ) : (
        <>
          {view.kind === "absent" && (
            <p className="roadmap-notice">
              {t("No policy recorded — every caller can see this project. Saving one records the choice below.")}
            </p>
          )}
          {view.kind === "not_stored" && (
            <p className="roadmap-notice">
              {t("This workspace has no stored policy for this project, so its access is not recorded as workspace-visible. Saving writes the first policy and pins its revision.")}
            </p>
          )}
          {draft && (
            <>
              <ProjectPolicySection
                project={project}
                sharesHeading={sharesHeading}
                hosted={hosted}
                myRole={myRole}
                view={view}
                draft={draft}
                privateOffered={privateOffered}
                locked={locked}
                editingLocked={editingLocked}
                dirty={dirty}
                pendingPrivate={pendingPrivate}
                policyReadOnlyReason={policyReadOnlyReason}
                error={error}
                adding={adding}
                busy={busy}
                handle={handle}
                roster={roster}
                rosterError={rosterError}
                agentGrantsSupported={agentGrantsSupported}
                agentRoster={agentRoster}
                agentRosterError={agentRosterError}
                lastOwnerProtected={lastOwnerProtected}
                accessModal={accessModal}
                modalError={modalError}
                onEdit={edit}
                onHandleChange={setHandle}
                onAddNativeGrant={() => void addNativeGrant()}
                onRemoveMember={removeMember}
                onAddHostedMember={addHostedMember}
                onChangeMemberRole={changeMemberRole}
                onAddHostedAgents={addHostedAgents}
                onRemoveAgentGrant={removeAgentGrant}
                onOpenModal={(modal) => {
                  setModalError(null);
                  setAccessModal(modal);
                }}
                onCloseModal={(clearError) => {
                  if (clearError) setModalError(null);
                  setAccessModal(null);
                }}
                onRetryRoster={() => setRosterAttempt((count) => count + 1)}
                onRetryAgentRoster={() => setAgentRosterAttempt((count) => count + 1)}
                onDiscard={(clearError) => {
                  if (clearError) setError(null);
                  setEdits(null);
                }}
                onSave={() => void save()}
              />

              {hosted === false && (
                <section className="card mt-4 max-w-2xl p-5" aria-label={t("Same change from the CLI")}>
                  <div className="slabel">{t("Same change from the CLI")}</div>
                  <pre className="mt-2 overflow-x-auto break-words whitespace-pre-wrap rounded border border-ink-700 bg-ink-900 p-3 font-mono text-label text-ink-200">
                    {cliCommand(project, draft)}
                  </pre>
                  <p className="mt-2 text-label text-ink-500">
                    {t("--grant is the full list; leaving it out clears every grant.")}
                  </p>
                </section>
              )}
            </>
          )}
        </>
      )}
            </>
          )}

          {effectiveTab === "general" && (
            <ProjectLifecycleSection
              project={project}
              lifecycle={lifecycle}
              lifecycleLocked={lifecycleLocked}
              lifecycleReadOnlyReason={lifecycleReadOnlyReason}
              openIssuesCount={openIssuesCount}
              work={work}
              workUnavailable={workUnavailable}
              onRetryWork={retryWork}
              confirmOpen={confirmOpen}
              confirmInput={confirmInput}
              lifecycleBusy={lifecycleBusy}
              lifecycleError={lifecycleError}
              onRetry={() => setLifecycleAttempt((n) => n + 1)}
              onConfirmOpenChange={setConfirmOpen}
              onConfirmInputChange={setConfirmInput}
              onLifecycleBusyChange={setLifecycleBusy}
              onLifecycleErrorChange={setLifecycleError}
              onLifecycleReady={(next) => setLifecycle({ kind: "ready", data: next })}
              onLifecycleChange={onLifecycleChange}
              onToast={onToast}
            />
          )}
        </div>
      </div>
    </main>
  );
}
