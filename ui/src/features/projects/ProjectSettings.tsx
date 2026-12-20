import { useEffect, useId, useMemo, useRef, useState } from "react";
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
import { IconAgents } from "../../ui/icons";
import { ResourceGate, StaleChip } from "../../ui/ResourceStatus";
import "../settings/settings-layout.css";
import {
  AddAgentModal,
  AddMemberModal,
  EditAgentModal,
  EditMemberModal,
  memberInitials,
} from "./ProjectAccessModals";
import { ProjectDetailsCard } from "./ProjectDetailsCard";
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
type LifecycleState =
  | { kind: "loading" }
  | { kind: "unsupported" }
  | { kind: "error"; message: string }
  | { kind: "ready"; data: ProjectLifecycle };

function roleLabelKey(role: ProjectMemberRole): string {
  if (role === "owner") return "Project Owner";
  if (role === "viewer") return "Viewer";
  return "Member";
}

type AccessModalState =
  | { kind: "add_member" }
  | { kind: "edit_member"; userId: string }
  | { kind: "add_agent" }
  | { kind: "edit_agent"; agentId: string };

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
  const { t, formatNumber } = useLocale();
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
  const confirmId = useId();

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
  const hostedRosterKnown = roster !== null;
  const agentRosterKnown = agentRoster !== null;
  const teamMembers = draft ? effectiveMembers(draft) : [];
  const teamMemberIds = new Set(teamMembers.map((entry) => entry.userId));
  const agentGrants = draft?.agentGrants ?? [];
  const grantedAgentIds = new Set(agentGrants);
  const ownerCount = teamMembers.filter((entry) => entry.role === "owner").length;
  const lastOwnerProtected = myRole === "owner" && ownerCount <= 1;
  const workspaceOwners = (roster ?? []).filter((member) => member.role === "owner");
  const ungrantedMembers = (roster ?? []).filter((row) => !teamMemberIds.has(row.userId));
  const ungrantedAgents = (agentRoster ?? []).filter((agent) => !grantedAgentIds.has(agent.id));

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
                              edit({
                                visibility: option,
                                grants: draft.members.map((m) => m.userId),
                              });
                            } else {
                              edit({ visibility: option });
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
                  <>
                    <div className="ps-section mt-5">
                      <div className="ps-section-head">
                        <div>
                          <div className="ps-section-title-row">
                            <span className="slabel">{t("Project Team")}</span>
                            <span className="ps-count-badge">{teamMembers.length}</span>
                          </div>
                          <p className="mt-1 text-label text-ink-500 m-0">
                            {draft.visibility === "private"
                              ? t("Explicitly granted workspace members and their project roles.")
                              : t("Members with explicit Project Owner or read-only Viewer overrides.")}
                          </p>
                        </div>
                        {!locked && (
                          <button
                            type="button"
                            className="btn btn-sm"
                            disabled={editingLocked || !hostedRosterKnown || ungrantedMembers.length === 0}
                            onClick={() => {
                              setModalError(null);
                              setAccessModal({ kind: "add_member" });
                            }}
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
                                setModalError(null);
                                setAccessModal({ kind: "edit_member", userId: entry.userId });
                              }}
                              onKeyDown={(event) => {
                                if (editingLocked) return;
                                if (event.key === "Enter" || event.key === " ") {
                                  event.preventDefault();
                                  setModalError(null);
                                  setAccessModal({ kind: "edit_member", userId: entry.userId });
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
                            {draft.visibility === "private"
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
                            onClick={() => setRosterAttempt((count) => count + 1)}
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
                              {(draft.visibility === "private" || agentGrants.length > 0) && (
                                <span className="ps-count-badge">{agentGrants.length}</span>
                              )}
                            </div>
                            <p className="mt-1 text-label text-ink-500 m-0">
                              {draft.visibility === "private"
                                ? t("Only granted workspace agent profiles can view, claim, or review issues here.")
                                : t("All active workspace agent profiles can access workspace-visible projects.")}
                            </p>
                          </div>
                          {!locked && draft.visibility === "private" && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              disabled={
                                editingLocked || !agentRosterKnown || ungrantedAgents.length === 0
                              }
                              onClick={() => {
                                setModalError(null);
                                setAccessModal({ kind: "add_agent" });
                              }}
                            >
                              + {t("Add agent")}
                            </button>
                          )}
                        </div>

                        {draft.visibility !== "private" && agentGrants.length > 0 && (
                          <p className="text-label text-warn m-0">
                            {t(
                              "Stored agent grants do not restrict access while this project is workspace-visible. Remove any inactive profiles before saving.",
                            )}
                          </p>
                        )}

                        {(draft.visibility === "private" || agentGrants.length > 0) && (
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
                                    setModalError(null);
                                    setAccessModal({ kind: "edit_agent", agentId });
                                  }}
                                  onKeyDown={(event) => {
                                    if (editingLocked) return;
                                    if (event.key === "Enter" || event.key === " ") {
                                      event.preventDefault();
                                      setModalError(null);
                                      setAccessModal({ kind: "edit_agent", agentId });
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

                        {agentRosterError && draft.visibility === "private" && (
                          <p className="mt-2 flex flex-wrap items-center gap-2 text-label text-warn m-0" role="status">
                            <span>
                              {t("The agent profile roster could not be read.")}
                            </span>
                            <button
                              type="button"
                              className="btn btn-sm"
                              onClick={() => setAgentRosterAttempt((count) => count + 1)}
                            >
                              {t("Retry agent roster")}
                            </button>
                          </p>
                        )}
                      </div>
                    )}
                  </>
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
                                onClick={() => removeMember(grant)}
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
                            onChange={(event) => setHandle(event.target.value)}
                            onKeyDown={(event) => {
                              if (event.key === "Enter") {
                                event.preventDefault();
                                void addNativeGrant();
                              }
                            }}
                            placeholder="users/alex"
                            aria-label={t("Grant a caller")}
                            spellCheck={false}
                          />
                          <button
                            type="button"
                            className="btn"
                            onClick={() => void addNativeGrant()}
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
                        onClick={() => {
                          setError(null);
                          setEdits(null);
                        }}
                        disabled={adding || busy}
                      >
                        {t("Discard")}
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm btn-primary"
                        onClick={() => void save()}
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
                      onClick={() => void save()}
                      disabled={!dirty || adding || busy || pendingPrivate || hosted === null}
                    >
                      {busy ? t("Saving…") : t("Save policy")}
                    </button>
                    {dirty && !busy && (
                      <button type="button" className="btn btn-ghost" onClick={() => setEdits(null)} disabled={adding}>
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
                  onAdd={addHostedMember}
                  onClose={() => {
                    setModalError(null);
                    setAccessModal(null);
                  }}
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
                      onSaveRole={changeMemberRole}
                      onRemove={removeMember}
                      onClose={() => setAccessModal(null)}
                    />
                  );
                })()}
              {hosted === true && !locked && accessModal?.kind === "add_agent" && (
                <AddAgentModal
                  agents={agentRoster ?? []}
                  grantedIds={grantedAgentIds}
                  busy={adding || busy}
                  error={modalError}
                  onGrant={addHostedAgents}
                  onClose={() => {
                    setModalError(null);
                    setAccessModal(null);
                  }}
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
                    onRemove={removeAgentGrant}
                    onClose={() => setAccessModal(null)}
                  />
                )}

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

          {effectiveTab === "general" && lifecycle.kind === "error" && (
            <section className="project-summary-card mt-4 max-w-2xl" aria-label={t("Project lifecycle")}>
              <div className="slabel">{t("Project lifecycle")}</div>
              <p className="mt-2 text-label text-fail" role="alert">{lifecycle.message}</p>
              <button
                type="button"
                className="btn btn-sm mt-3"
                onClick={() => setLifecycleAttempt((n) => n + 1)}
              >
                {t("Retry")}
              </button>
            </section>
          )}

          {effectiveTab === "general" && lifecycle.kind === "ready" && (
            <section className="project-summary-card mt-4 max-w-2xl" aria-label={t("Project lifecycle")}>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="slabel">{t("Project lifecycle")}</div>
                <span className="num text-micro text-ink-500">
                  {lifecycle.data.archived ? t("Archived") : t("Active")}
                </span>
              </div>

              {lifecycle.data.archived ? (
                <>
                  <p className="mt-2 text-secondary text-ink-300">
                    {t(
                      "This project is archived and hidden from active boards, sidebars, and search. Its issues remain readable via direct link.",
                    )}
                  </p>
                  {lifecycle.data.archived_at && (
                    <p className="mt-2 text-label text-ink-400">
                      {t("Archived at")} {lifecycle.data.archived_at}
                      {lifecycle.data.archived_by ? ` · ${lifecycle.data.archived_by}` : ""}
                    </p>
                  )}
                  <p className="mt-2 text-label text-ink-500">
                    {t(
                      "Restoring returns the project to active listings and re-enables writes. Prior runs are not restarted.",
                    )}
                  </p>
                  {lifecycleReadOnlyReason && (
                    <p className="mt-3 text-label text-ink-400">{lifecycleReadOnlyReason}</p>
                  )}
                  {lifecycleError && (
                    <div className="mt-3 rounded border border-fail/30 bg-fail/5 p-3 text-secondary text-fail" role="alert">
                      <div>
                        {t("This project could not be archived right now. Finish any active work or check your permissions, then try again.")}
                      </div>
                      <details className="mt-1.5 text-micro text-ink-400">
                        <summary className="cursor-pointer select-none">{t("Technical details")}</summary>
                        <pre className="mt-1 whitespace-pre-wrap break-all font-mono">{lifecycleError}</pre>
                      </details>
                    </div>
                  )}
                  {!lifecycleLocked && (
                    <div className="mt-4">
                      <button
                        type="button"
                        className="btn btn-primary"
                        disabled={lifecycleBusy}
                        onClick={() => {
                          setLifecycleBusy(true);
                          setLifecycleError(null);
                          api
                            .restoreProject(project, {
                              confirmation: project,
                              expected_revision: lifecycle.data.revision,
                            })
                            .then((next) => {
                              setLifecycle({ kind: "ready", data: next });
                              onLifecycleChange?.(next);
                              onToast(`${project} ${t("restored")}`);
                            })
                            .catch((e: unknown) => {
                              setLifecycleError(
                                e instanceof Error ? e.message : "Could not restore project",
                              );
                            })
                            .finally(() => setLifecycleBusy(false));
                        }}
                      >
                        {lifecycleBusy ? t("Restoring…") : t("Restore project")}
                      </button>
                    </div>
                  )}
                </>
              ) : (
                <>
                  <p className="mt-2 text-secondary text-ink-300">
                    {t(
                      "Archive this project to hide it from active views and freeze writes while keeping existing issues readable.",
                    )}
                  </p>
                  {work && (
                    <ResourceGate state={work} loading="Reading project work…" failed="Project work could not be loaded" onRetry={retryWork} />
                  )}
                  {work?.status === "stale" && (
                    <div role="status">
                      <StaleChip state={work} />
                      <button type="button" className="lnk ml-2" onClick={retryWork}>{t("retry")}</button>
                    </div>
                  )}
                  {openIssuesCount !== undefined && openIssuesCount > 0 && (
                    <p className="mt-3 text-label text-warn" role="status">
                      {formatNumber(openIssuesCount)} {t("open issues remain in this project. Idle open issues will stay read-only while archived.")}
                    </p>
                  )}
                  {lifecycle.data.blockers.length > 0 && (
                    <div className="mt-3 rounded border border-amber-500/30 bg-amber-500/5 p-3 text-label text-warn">
                      <div className="font-medium">{t("Active work must settle before archiving:")}</div>
                      <ul className="mt-1 list-disc pl-5">
                        {lifecycle.data.blockers.map((item) => (
                          <li key={item} className="num break-all">{item}</li>
                        ))}
                      </ul>
                    </div>
                  )}
                  {lifecycleReadOnlyReason && (
                    <p className="mt-3 text-label text-ink-400">{lifecycleReadOnlyReason}</p>
                  )}
                  {lifecycleError && (
                    <div className="mt-3 rounded border border-fail/30 bg-fail/5 p-3 text-secondary text-fail" role="alert">
                      <div>
                        {t("This project could not be archived right now. Finish any active work or check your permissions, then try again.")}
                      </div>
                      <details className="mt-1.5 text-micro text-ink-400">
                        <summary className="cursor-pointer select-none">{t("Technical details")}</summary>
                        <pre className="mt-1 whitespace-pre-wrap break-all font-mono">{lifecycleError}</pre>
                      </details>
                    </div>
                  )}
                  {!lifecycleLocked && !confirmOpen && (
                    <div className="mt-4">
                      <button
                        type="button"
                        className="btn"
                        disabled={lifecycleBusy || workUnavailable || lifecycle.data.blockers.length > 0}
                        onClick={() => {
                          setConfirmOpen(true);
                          setConfirmInput("");
                          setLifecycleError(null);
                        }}
                      >
                        {t("Archive project")}
                      </button>
                    </div>
                  )}
                  {!lifecycleLocked && confirmOpen && (
                    <div className="mt-4 rounded border border-ink-700 bg-ink-900 p-3">
                      <label htmlFor={confirmId} className="block text-label text-ink-200">
                        {t("Type the exact project key to confirm")}:{" "}
                        <code className="num text-ink-100">{project}</code>
                      </label>
                      <input
                        id={confirmId}
                        type="text"
                        className="input mt-2 w-full max-w-xs"
                        value={confirmInput}
                        onChange={(e) => setConfirmInput(e.target.value)}
                        placeholder={project}
                        autoComplete="off"
                        disabled={lifecycleBusy}
                      />
                      <div className="mt-3 flex flex-wrap items-center gap-2">
                        <button
                          type="button"
                          className="btn btn-primary"
                          disabled={
                            lifecycleBusy ||
                            workUnavailable ||
                            confirmInput.trim() !== project ||
                            lifecycle.data.blockers.length > 0
                          }
                          onClick={() => {
                            setLifecycleBusy(true);
                            setLifecycleError(null);
                            api
                              .archiveProject(project, {
                                confirmation: confirmInput.trim(),
                                expected_revision: lifecycle.data.revision,
                              })
                              .then((next) => {
                                setLifecycle({ kind: "ready", data: next });
                                setConfirmOpen(false);
                                setConfirmInput("");
                                onLifecycleChange?.(next);
                                onToast(`${project} ${t("archived")}`);
                              })
                              .catch((e: unknown) => {
                                setLifecycleError(
                                  e instanceof Error ? e.message : "Could not archive project",
                                );
                              })
                              .finally(() => setLifecycleBusy(false));
                          }}
                        >
                          {lifecycleBusy ? t("Archiving…") : t("Confirm archive")}
                        </button>
                        <button
                          type="button"
                          className="btn btn-ghost"
                          disabled={lifecycleBusy}
                          onClick={() => {
                            setConfirmOpen(false);
                            setConfirmInput("");
                            setLifecycleError(null);
                          }}
                        >
                          {t("Cancel")}
                        </button>
                      </div>
                    </div>
                  )}
                </>
              )}
            </section>
          )}
        </div>
      </div>
    </main>
  );
}
