import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { useLocale } from "../../lib/locale";
import { privateSessionGeneration } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import type {
  ProjectReviewWorkflow as ProjectReviewWorkflowConfig,
  ReviewWorkflowAction,
  ReviewWorkflowSlot,
} from "../../lib/types";
import { useQuery } from "../../lib/useResource";
import "../settings/settings-layout.css";
import type { PolicyView } from "./policyContract";
import {
  ReviewPassDrawer,
  type DrawerTarget,
  type SlotForm,
} from "./ReviewPassDrawer";
import {
  ReviewWorkflowSaveBar,
  ReviewWorkflowStagesList,
} from "./ReviewWorkflowStagesList";
import {
  buildReviewWorkflowPayload,
  canUseEnqueuePr,
  cloneWorkflow,
  hasPrDeliveryBindings,
  isWorkflowDirty,
  presetSuggestedWorkflow,
  presetWorkflowDefaults,
  validateWorkflowDraft,
} from "./reviewWorkflowModel";

export function ProjectReviewWorkflow({
  project,
  preset,
  archived = false,
  sessionBlock = null,
  projectPolicy,
  onOpenTeamAccess,
  onToast,
}: {
  project: string;
  preset?: string | null;
  archived?: boolean;
  sessionBlock?: string | null;
  projectPolicy?: PolicyView;
  onOpenTeamAccess?: () => void;
  onToast: (text: string) => void;
}) {
  const { t } = useLocale();
  const resource = resources.projectReviewWorkflow(project);
  const state = useQuery(resource);

  const [draft, setDraft] = useState<ProjectReviewWorkflowConfig | null>(null);
  const [syncedProject, setSyncedProject] = useState<string>("");
  const [syncedSignature, setSyncedSignature] = useState<string>("");
  const [drawerTarget, setDrawerTarget] = useState<DrawerTarget | null>(null);
  const [slotForm, setSlotForm] = useState<SlotForm | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const activeRef = useRef({ project, gen: privateSessionGeneration() });
  useEffect(() => {
    mountedRef.current = true;
    activeRef.current = { project, gen: privateSessionGeneration() };
    return () => {
      mountedRef.current = false;
    };
  }, [project]);

  const readyData =
    state.status === "ok" && state.data && state.data.state !== "unsupported"
      ? state.data
      : null;
  const savedWorkflow = readyData?.review_workflow ?? null;
  const serverSignature = readyData
    ? `${readyData.project}:${readyData.revision ?? "none"}:${JSON.stringify(savedWorkflow)}`
    : "";

  useEffect(() => {
    if (!readyData) return;
    const switchedProject = readyData.project !== syncedProject;
    const locallyDirty = !switchedProject && isWorkflowDirty(draft, savedWorkflow);
    if (switchedProject || (!locallyDirty && serverSignature !== syncedSignature)) {
      setDraft(cloneWorkflow(readyData.review_workflow));
      setSyncedProject(readyData.project);
      setSyncedSignature(serverSignature);
      setSaveError(null);
      setDrawerTarget(null);
      setSlotForm(null);
    }
  }, [draft, readyData, savedWorkflow, serverSignature, syncedProject, syncedSignature]);

  const presetDefaults = useMemo(() => presetWorkflowDefaults(preset), [preset]);
  const profiles = useMemo(() => readyData?.profiles ?? [], [readyData]);
  const activeProfiles = useMemo(
    () => profiles.filter((p) => p.status === "active"),
    [profiles],
  );
  const profileById = useMemo(
    () => new Map(profiles.map((p) => [p.id, p])),
    [profiles],
  );

  if (state.status === "loading") {
    return (
      <section className="project-summary-card max-w-2xl" aria-label={t("Review & Delivery")}>
        <p className="text-label text-ink-500 m-0">{t("Loading review workflow…")}</p>
      </section>
    );
  }

  if (state.status === "failed") {
    const msg = state.error ?? t("Could not load review workflow.");
    return (
      <section className="project-summary-card max-w-2xl" aria-label={t("Review & Delivery")}>
        <h2 className="text-section text-ink-100 font-semibold">{t("Review & Delivery")}</h2>
        <p className="text-label text-fail m-0" role="alert">{msg}</p>
        <div className="mt-3">
          <button type="button" className="btn btn-sm btn-ghost" onClick={() => void resource.refresh()}>
            {t("Retry")}
          </button>
        </div>
      </section>
    );
  }

  if (!readyData) {
    return (
      <section className="project-summary-card max-w-2xl" aria-label={t("Review & Delivery")}>
        <h2 className="text-section text-ink-100 font-semibold">{t("Review & Delivery")}</h2>
        <p className="text-label text-ink-500 m-0 mt-1">
          {t("Review workflow settings are not available on this workspace yet.")}
        </p>
      </section>
    );
  }

  const data = readyData;
  const canManage = data.can_manage && !archived && sessionBlock === null;
  const privateAgentGrants =
    projectPolicy?.kind === "recorded" &&
    projectPolicy.visibility === "private" &&
    projectPolicy.agentGrants !== undefined
      ? new Set(projectPolicy.agentGrants)
      : null;
  const eligibleActiveProfiles = privateAgentGrants
    ? activeProfiles.filter((p) => privateAgentGrants.has(p.id))
    : activeProfiles;
  const dirty = isWorkflowDirty(draft, savedWorkflow);
  const workflowContext = {
    repos: data.repos,
    delivery: data.delivery,
    assigned_reviews: data.assigned_reviews,
  };
  const prEligible = canUseEnqueuePr(workflowContext);
  const prBindingsActive = hasPrDeliveryBindings(workflowContext);
  const validation = validateWorkflowDraft(draft, {
    ...workflowContext,
    profiles: data.profiles,
    grantedAgentIds: privateAgentGrants,
    t,
  });
  const duplicateProfileSet = new Set([
    ...validation.duplicateStageOneProfiles,
    ...validation.duplicateWorkflowProfiles,
  ]);
  const ungrantedProfileSet = new Set(validation.ungrantedProfiles);

  const openNewSlotDrawer = (defaultStage: number) => {
    const usedIds = new Set(
      (draft?.action === "enqueue_pr"
        ? (draft?.stages ?? []).flatMap((stage) => stage.slots)
        : (draft?.stages[0]?.slots ?? [])
      )
        .map((slot) => slot.profile)
        .filter(Boolean),
    );
    const preferredProfile =
      (defaultStage === 0 || draft?.action === "enqueue_pr"
        ? eligibleActiveProfiles.find((p) => !usedIds.has(p.id))
        : eligibleActiveProfiles[0]) ?? eligibleActiveProfiles[0];
    setSlotForm({
      stageIndex: defaultStage,
      key: "",
      profile: preferredProfile?.id ?? "",
      evidence_kind: "general",
      brief: "",
    });
    setDrawerTarget({ mode: "new", defaultStage });
  };

  const openEditSlotDrawer = (stageIndex: number, slotIndex: number) => {
    const slot = draft?.stages[stageIndex]?.slots[slotIndex];
    if (!slot) return;
    setSlotForm({
      stageIndex,
      key: slot.key,
      profile: slot.profile,
      evidence_kind: slot.evidence_kind ?? "general",
      brief: slot.brief,
    });
    setDrawerTarget({ mode: "edit", stageIndex, slotIndex });
  };

  const handleActionChange = (nextAction: ReviewWorkflowAction) => {
    if (!canManage) return;
    if (nextAction === "enqueue_pr" && !prEligible) return;
    if (nextAction === "accept_artifact" && prBindingsActive) return;
    setSaveError(null);
    setDraft((prev) => {
      if (!prev) {
        const seeded = presetSuggestedWorkflow(preset, eligibleActiveProfiles, workflowContext);
        return { ...seeded, action: nextAction };
      }
      return {
        action: nextAction,
        stages: prev.stages.map((stage) => ({
          slots: stage.slots.map((slot) =>
            nextAction === "enqueue_pr"
              ? { ...slot, evidence_kind: slot.evidence_kind ?? "general" }
              : { key: slot.key, profile: slot.profile, brief: slot.brief },
          ),
        })),
      };
    });
  };

  const handleSeedPreset = () => {
    if (!canManage) return;
    if (privateAgentGrants !== null && eligibleActiveProfiles.length === 0) return;
    setSaveError(null);
    setDraft(presetSuggestedWorkflow(preset, eligibleActiveProfiles, workflowContext));
  };

  const closeDrawer = () => {
    setDrawerTarget(null);
    setSlotForm(null);
  };

  const applyDrawerSlot = () => {
    if (!canManage || !slotForm || !drawerTarget) return;
    const targetAction: ReviewWorkflowAction =
      draft?.action ??
      (prBindingsActive && prEligible
        ? "enqueue_pr"
        : presetDefaults.defaultAction === "enqueue_pr" && prEligible
          ? "enqueue_pr"
          : "accept_artifact");
    const nextSlot: ReviewWorkflowSlot = {
      key: slotForm.key.trim(),
      profile: slotForm.profile.trim(),
      brief: slotForm.brief.trim(),
      ...(targetAction === "enqueue_pr" ? { evidence_kind: slotForm.evidence_kind } : {}),
    };

    setDraft((prev) => {
      const base = prev ? cloneWorkflow(prev)! : { action: targetAction, stages: [{ slots: [] }] };
      while (base.stages.length <= slotForm.stageIndex) {
        base.stages.push({ slots: [] });
      }
      if (drawerTarget.mode === "edit") {
        const oldStage = base.stages[drawerTarget.stageIndex];
        if (oldStage) {
          if (drawerTarget.stageIndex === slotForm.stageIndex) {
            oldStage.slots[drawerTarget.slotIndex] = nextSlot;
          } else {
            oldStage.slots.splice(drawerTarget.slotIndex, 1);
            base.stages[slotForm.stageIndex]!.slots.push(nextSlot);
          }
        }
      } else {
        base.stages[slotForm.stageIndex]!.slots.push(nextSlot);
      }
      const cleanedStages = base.stages.filter((s) => s.slots.length > 0);
      return {
        action: base.action,
        stages: cleanedStages.length > 0 ? cleanedStages : [{ slots: [nextSlot] }],
      };
    });
    setDrawerTarget(null);
    setSlotForm(null);
  };

  const removeDrawerSlot = () => {
    if (!canManage || !drawerTarget || drawerTarget.mode !== "edit") return;
    setDraft((prev) => {
      if (!prev) return null;
      const next = cloneWorkflow(prev)!;
      const stage = next.stages[drawerTarget.stageIndex];
      if (stage) stage.slots.splice(drawerTarget.slotIndex, 1);
      const nonEmpty = next.stages.filter((s) => s.slots.length > 0);
      if (nonEmpty.length === 0) return null;
      return { action: next.action, stages: nonEmpty };
    });
    setDrawerTarget(null);
    setSlotForm(null);
  };

  const handleSave = async () => {
    if (!canManage || !dirty || !validation.valid || saving) return;
    const capture = { project, gen: privateSessionGeneration() };
    const stale = () =>
      !mountedRef.current ||
      activeRef.current.project !== capture.project ||
      activeRef.current.gen !== capture.gen;
    setSaving(true);
    setSaveError(null);
    try {
      const payload = buildReviewWorkflowPayload(draft);
      const updated = await api.saveProjectReviewWorkflow(project, {
        expected_revision: data.revision,
        review_workflow: payload,
      });
      if (stale()) return;
      resources.projectReviewWorkflow(project).write(() => updated);
      setDraft(cloneWorkflow(updated.review_workflow));
      setSyncedProject(updated.project);
      setSyncedSignature(
        `${updated.project}:${updated.revision ?? "none"}:${JSON.stringify(updated.review_workflow)}`,
      );
      onToast(t("Review workflow saved."));
    } catch (error) {
      if (stale()) return;
      if (error instanceof ApiError && error.status === 409) {
        if (error.code === "project_archived") {
          setSaveError(t("This project is archived. Restore it before changing its review workflow."));
        } else {
          setSaveError(t("Workflow changed elsewhere. Reloading the latest revision…"));
          void resource.refresh();
        }
      } else {
        setSaveError(error instanceof Error ? error.message : t("Could not save review workflow."));
      }
    } finally {
      if (!stale()) setSaving(false);
    }
  };

  const handleDiscard = () => {
    setSaveError(null);
    setDraft(cloneWorkflow(savedWorkflow));
  };

  const currentAction: ReviewWorkflowAction =
    draft?.action ??
    (prBindingsActive && prEligible
      ? "enqueue_pr"
      : presetDefaults.defaultAction === "enqueue_pr" && prEligible
        ? "enqueue_pr"
        : "accept_artifact");

  const accessWarn =
    privateAgentGrants !== null &&
    (eligibleActiveProfiles.length === 0 || ungrantedProfileSet.size > 0);

  return (
    <section className="project-summary-card max-w-2xl prw-card" aria-label={t("Review & Delivery")}>
      <div className="prw-head">
        <div>
          <h2 className="text-section text-ink-100 font-semibold">{t("Review & Delivery")}</h2>
          <p className="text-label text-ink-500 m-0 mt-1">
            {t("Configure which agent profiles review work on this project and what happens after every pass clears.")}
          </p>
        </div>
        {canManage && draft !== null && (
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            onClick={() => {
              setSaveError(null);
              setDraft(null);
            }}
          >
            {t("Reset to default")}
          </button>
        )}
      </div>

      {archived && (
        <p className="text-label text-warn m-0">
          {t("This project is archived. Restore it before changing its review workflow.")}
        </p>
      )}
      {!archived && sessionBlock !== null && (
        <p className="text-label text-ink-400 m-0">{sessionBlock}</p>
      )}
      {!archived && sessionBlock === null && !data.can_manage && (
        <p className="text-label text-ink-400 m-0">
          {t("Only Workspace Owners can change this project's review workflow.")}
        </p>
      )}
      {privateAgentGrants !== null && (
        <div
          className={`prw-access-notice${accessWarn ? " is-warn" : ""}`}
          role={accessWarn ? "status" : undefined}
        >
          <div className="prw-access-copy">
            <strong className={`text-label ${accessWarn ? "text-warn" : "text-ink-200"}`}>
              {eligibleActiveProfiles.length === 0
                ? t("No agent profiles have access to this private project yet.")
                : `${t("Only granted agent profiles can review this private project")} (${eligibleActiveProfiles.length}/${activeProfiles.length}).`}
            </strong>
            <span className="text-micro text-ink-400">
              {eligibleActiveProfiles.length === 0
                ? t("Grant at least one active reviewer profile in Team & Access before configuring or running review passes.")
                : t("Passes using ungranted workspace profiles cannot be saved until granted in Team & Access.")}
            </span>
          </div>
          {canManage && onOpenTeamAccess && (
            <button type="button" className="btn btn-sm" onClick={onOpenTeamAccess}>
              {t("Manage agent access")}
            </button>
          )}
        </div>
      )}

      <div className="settings-rows" role="group" aria-label={t("Completion action")}>
        <div className="settings-row prw-action-row">
          <div className="settings-row-text">
            <b>{t("When all passes pass")}</b>
          </div>
          <div className="prw-action-choices">
            <button
              type="button"
              className={`prw-choice${currentAction === "accept_artifact" ? " is-active" : ""}`}
              disabled={!canManage || prBindingsActive}
              title={
                prBindingsActive
                  ? t("Clear PR repositories and delivery policy first to use artifact acceptance workflows.")
                  : undefined
              }
              onClick={() => handleActionChange("accept_artifact")}
            >
              <span>{t("Accept deliverable")}</span>
              <small>
                {prBindingsActive
                  ? t("Unavailable while PR delivery policy is bound")
                  : t("Best for docs, proposals, designs, and marketing assets")}
              </small>
            </button>
            <button
              type="button"
              className={`prw-choice${currentAction === "enqueue_pr" ? " is-active" : ""}`}
              disabled={!canManage || !prEligible}
              title={
                !prEligible
                  ? t("Bind a repository and save a delivery policy first.")
                  : undefined
              }
              onClick={() => handleActionChange("enqueue_pr")}
            >
              <span>{t("Enqueue PR")}</span>
              <small>
                {prEligible
                  ? t("Gate pull request merge queue on agent reviews")
                  : t("Requires bound repo + saved delivery policy")}
              </small>
            </button>
          </div>
        </div>
      </div>

      <ReviewWorkflowStagesList
        draft={draft}
        canManage={canManage}
        presetDefaults={presetDefaults}
        profileById={profileById}
        duplicateProfileSet={duplicateProfileSet}
        ungrantedProfileSet={ungrantedProfileSet}
        seedDisabled={privateAgentGrants !== null && eligibleActiveProfiles.length === 0}
        onSeedPreset={handleSeedPreset}
        onOpenNewSlot={openNewSlotDrawer}
        onOpenEditSlot={openEditSlotDrawer}
      />

      <ReviewWorkflowSaveBar
        draft={draft}
        canManage={canManage}
        dirty={dirty}
        validation={validation}
        saving={saving}
        saveError={saveError}
        onDiscard={handleDiscard}
        onSave={() => void handleSave()}
      />

      {drawerTarget && slotForm && (
        <ReviewPassDrawer
          drawerTarget={drawerTarget}
          slotForm={slotForm}
          setSlotForm={setSlotForm}
          draft={draft}
          currentAction={currentAction}
          canManage={canManage}
          presetDefaults={presetDefaults}
          activeProfiles={activeProfiles}
          eligibleActiveProfiles={eligibleActiveProfiles}
          profileById={profileById}
          privateAgentGrants={privateAgentGrants}
          onOpenTeamAccess={onOpenTeamAccess}
          onClose={closeDrawer}
          onApply={applyDrawerSlot}
          onRemove={removeDrawerSlot}
        />
      )}
    </section>
  );
}
