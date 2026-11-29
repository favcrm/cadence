import { useEffect, useId, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { useLocale } from "../../lib/locale";
import { privateSessionGeneration } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import type {
  ProjectReviewWorkflow as ProjectReviewWorkflowConfig,
  ReviewWorkflowAction,
  ReviewWorkflowEvidenceKind,
  ReviewWorkflowSlot,
} from "../../lib/types";
import { useQuery } from "../../lib/useResource";
import Select from "../../ui/Select";
import SettingsDrawer from "../settings/SettingsDrawer";
import "../settings/settings-layout.css";
import type { PolicyView } from "./policyContract";
import {
  MAX_BRIEF_LENGTH,
  SLOT_KEY_PATTERN,
  buildReviewWorkflowPayload,
  canUseEnqueuePr,
  cloneWorkflow,
  hasPrDeliveryBindings,
  isWorkflowDirty,
  presetSuggestedWorkflow,
  presetWorkflowDefaults,
  validateWorkflowDraft,
} from "./reviewWorkflowModel";

type DrawerTarget =
  | { mode: "new"; defaultStage: number }
  | { mode: "edit"; stageIndex: number; slotIndex: number };

type SlotForm = {
  stageIndex: number;
  key: string;
  profile: string;
  evidence_kind: ReviewWorkflowEvidenceKind;
  brief: string;
};

const EVIDENCE_KIND_OPTIONS: ReadonlyArray<{ value: ReviewWorkflowEvidenceKind; label: string }> = [
  { value: "general", label: "General review" },
  { value: "standards", label: "Code standards" },
  { value: "spec-security", label: "Spec & security" },
];

function evidenceKindLabel(kind: ReviewWorkflowEvidenceKind): string {
  return EVIDENCE_KIND_OPTIONS.find((item) => item.value === kind)?.label ?? kind;
}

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
  const baseId = useId();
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

  const activeStageOneIds = draft?.stages[0]?.slots.map((s) => s.profile) ?? [];
  const allWorkflowProfileEntries =
    draft?.stages.flatMap((stage, sIdx) =>
      stage.slots.map((slot, slIdx) => ({ sIdx, slIdx, profile: slot.profile })),
    ) ?? [];
  const drawerDuplicateProfile =
    Boolean(
      slotForm &&
        slotForm.profile &&
        (currentAction === "enqueue_pr"
          ? allWorkflowProfileEntries.some(
              (entry) =>
                !(
                  drawerTarget?.mode === "edit" &&
                  drawerTarget.stageIndex === entry.sIdx &&
                  drawerTarget.slotIndex === entry.slIdx
                ) && entry.profile === slotForm.profile,
            )
          : slotForm.stageIndex === 0 &&
            activeStageOneIds.some(
              (profileId, idx) =>
                !(
                  drawerTarget?.mode === "edit" &&
                  drawerTarget.stageIndex === 0 &&
                  idx === drawerTarget.slotIndex
                ) && profileId === slotForm.profile,
            )),
    );

  const existingSlotKeys = new Set(
    (draft?.stages ?? []).flatMap((stage, sIdx) =>
      stage.slots
        .filter(
          (_, slIdx) =>
            !(
              drawerTarget?.mode === "edit" &&
              drawerTarget.stageIndex === sIdx &&
              drawerTarget.slotIndex === slIdx
            ),
        )
        .map((s) => s.key.trim()),
    ),
  );

  const slotKeyValid = slotForm ? SLOT_KEY_PATTERN.test(slotForm.key.trim()) : false;
  const slotKeyUnique = slotForm ? !existingSlotKeys.has(slotForm.key.trim()) : false;
  const slotBriefValid = slotForm
    ? slotForm.brief.trim().length > 0 && slotForm.brief.length <= MAX_BRIEF_LENGTH
    : false;
  const drawerFormValid = Boolean(
    slotForm &&
      slotKeyValid &&
      slotKeyUnique &&
      slotForm.profile.trim().length > 0 &&
      slotBriefValid &&
      !drawerDuplicateProfile,
  );

  const drawerProfileOptions = (() => {
    const base = eligibleActiveProfiles.map((p) => ({
      value: p.id,
      label: `${p.name} (${p.role})`,
    }));
    if (slotForm?.profile && !base.some((opt) => opt.value === slotForm.profile)) {
      const existing = profileById.get(slotForm.profile);
      const ungrantedSuffix =
        privateAgentGrants !== null && !privateAgentGrants.has(slotForm.profile)
          ? ` — ${t("no project access")}`
          : "";
      base.unshift({
        value: slotForm.profile,
        label: existing
          ? `${existing.name} (${existing.role})${ungrantedSuffix}`
          : `${slotForm.profile}${ungrantedSuffix}`,
      });
    }
    return base;
  })();

  const drawerProfileUngranted = Boolean(
    privateAgentGrants !== null &&
      slotForm?.profile &&
      !privateAgentGrants.has(slotForm.profile),
  );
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

      {draft === null ? (
        <div className="settings-rows">
          <div className="settings-row">
            <div className="settings-row-text">
              <b>{t("Default rules")}</b>
              <small>
                {t("Using workspace defaults")} ({t(presetDefaults.label)})
              </small>
            </div>
            {canManage && (
              <div className="prw-row-actions">
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  disabled={privateAgentGrants !== null && eligibleActiveProfiles.length === 0}
                  onClick={handleSeedPreset}
                >
                  {t("Seed preset defaults")}
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  onClick={() => openNewSlotDrawer(0)}
                >
                  {t("Add review pass")}
                </button>
              </div>
            )}
          </div>
        </div>
      ) : (
        <div className="prw-stages">
          {draft.stages.map((stage, stageIndex) => (
            <div key={stageIndex} className="prw-stage-group">
              <div className="prw-stage-head">
                <span className="text-micro font-medium uppercase tracking-wider text-ink-400">
                  {stageIndex === 0
                    ? t("Stage 1 · Parallel reviewers")
                    : `${t("Stage")} ${stageIndex + 1} · ${t("Follow-up gate")}`}
                </span>
                {canManage && (
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    onClick={() => openNewSlotDrawer(stageIndex)}
                  >
                    {t("Add pass")}
                  </button>
                )}
              </div>

              <div className="settings-rows">
                {stage.slots.map((slot, slotIndex) => {
                  const prof = profileById.get(slot.profile);
                  const isDupProfile =
                    duplicateProfileSet.has(slot.profile) &&
                    (draft.action === "enqueue_pr" || stageIndex === 0);
                  const isUngranted = ungrantedProfileSet.has(slot.profile);
                  const rowInvalid = isDupProfile || isUngranted;
                  return (
                    <div
                      key={`${stageIndex}-${slot.key}-${slotIndex}`}
                      role="button"
                      tabIndex={0}
                      aria-label={`${canManage ? t("Edit review pass") : t("Review pass details")}: ${slot.key}`}
                      className={`settings-row prw-slot-row is-interactive${rowInvalid ? " is-invalid" : ""}`}
                      onClick={() => openEditSlotDrawer(stageIndex, slotIndex)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          openEditSlotDrawer(stageIndex, slotIndex);
                        }
                      }}
                    >
                      <div className="settings-row-text prw-slot-main">
                        <div className="prw-slot-title">
                          <span className="font-mono text-label text-ink-100">{slot.key}</span>
                          <span className="prw-profile-badge">
                            {prof ? prof.name : slot.profile || t("Unassigned")}
                          </span>
                          {draft.action === "enqueue_pr" && slot.evidence_kind && (
                            <span className="prw-kind-pill">
                              {t(evidenceKindLabel(slot.evidence_kind))}
                            </span>
                          )}
                          {isDupProfile && (
                            <span className="prw-warn-pill">{t("Duplicate Stage 1 profile")}</span>
                          )}
                          {isUngranted && (
                            <span className="prw-warn-pill">{t("No project access")}</span>
                          )}
                        </div>
                        <small className="prw-slot-brief">{slot.brief}</small>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          ))}

          {canManage && draft.stages.length < 2 && (
            <div>
              <button
                type="button"
                className="btn btn-sm btn-ghost"
                onClick={() => openNewSlotDrawer(1)}
              >
                {t("Add Stage 2 follow-up pass")}
              </button>
            </div>
          )}
        </div>
      )}

      {draft !== null && !validation.valid && (
        <div className="prw-validation-box" role="status">
          {validation.errors.map((err) => (
            <p key={err} className="text-label text-fail m-0">
              {err}
            </p>
          ))}
        </div>
      )}

      {saveError && (
        <p className="text-label text-fail m-0" role="alert">
          {saveError}
        </p>
      )}

      {canManage && dirty && (
        <div className="prw-savebar" role="region" aria-label={t("Unsaved review workflow changes")}>
          <span className="text-label text-ink-200">
            {draft === null
              ? t("Workflow will clear back to workspace defaults.")
              : t("Unsaved review workflow changes")}
          </span>
          <div className="prw-savebar-actions">
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={saving}
              onClick={handleDiscard}
            >
              {t("Discard")}
            </button>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={saving || !validation.valid}
              onClick={() => void handleSave()}
            >
              {saving ? t("Saving…") : t("Save workflow")}
            </button>
          </div>
        </div>
      )}

      {drawerTarget && slotForm && (
        <SettingsDrawer
          title={
            drawerTarget.mode === "new"
              ? t("Add review pass")
              : canManage
                ? t("Edit review pass")
                : t("Review pass details")
          }
          onClose={() => {
            setDrawerTarget(null);
            setSlotForm(null);
          }}
        >
          {canManage && drawerTarget.mode === "new" && (
            <div className="grid gap-1.5">
              <span className="text-micro text-ink-400">{t("Quick templates")}</span>
              <div className="prw-chip-row">
                {[...presetDefaults.starterSlots, ...presetDefaults.suggestions].map((tpl) => (
                  <button
                    key={tpl.key}
                    type="button"
                    title={t(tpl.label)}
                    className="prw-template-chip"
                    onClick={() =>
                      setSlotForm((prev) =>
                        prev
                          ? {
                              ...prev,
                              key: tpl.key,
                              evidence_kind: tpl.evidence_kind ?? prev.evidence_kind,
                              brief: tpl.brief,
                            }
                          : prev,
                      )
                    }
                  >
                    + {tpl.key}
                  </button>
                ))}
              </div>
            </div>
          )}

          <label className="sfield" htmlFor={`${baseId}-key`}>
            <span className="sfield-label">{t("Pass key")}</span>
            <input
              id={`${baseId}-key`}
              type="text"
              className="field"
              value={slotForm.key}
              disabled={!canManage}
              placeholder={t("e.g. standards, brand-voice, legal-check")}
              onChange={(e) =>
                setSlotForm((prev) => (prev ? { ...prev, key: e.target.value } : prev))
              }
            />
            {slotForm.key.trim().length > 0 && !slotKeyValid && (
              <small className="sfield-error text-fail">
                {t("Use letters, digits, '.', '_', ':', or '-' without spaces.")}
              </small>
            )}
            {slotForm.key.trim().length > 0 && slotKeyValid && !slotKeyUnique && (
              <small className="sfield-error text-fail">
                {t("Another pass already uses this key.")}
              </small>
            )}
          </label>

          <div className="sfield">
            <span className="sfield-label">{t("Stage")}</span>
            <Select
              aria-label={t("Stage")}
              value={String(slotForm.stageIndex)}
              disabled={!canManage}
              options={[
                { value: "0", label: t("Stage 1 (parallel)") },
                { value: "1", label: t("Stage 2 (follow-up)") },
              ]}
              onChange={(val) =>
                setSlotForm((prev) => (prev ? { ...prev, stageIndex: Number(val) } : prev))
              }
            />
          </div>

          <div className="sfield">
            <span className="sfield-label">{t("Agent profile")}</span>
            <Select
              aria-label={t("Agent profile")}
              value={slotForm.profile}
              disabled={!canManage || drawerProfileOptions.length === 0}
              placeholder={
                privateAgentGrants !== null && eligibleActiveProfiles.length === 0
                  ? t("No granted agent profiles")
                  : activeProfiles.length === 0
                    ? t("No active profiles")
                    : t("Choose agent profile")
              }
              options={drawerProfileOptions}
              onChange={(val) =>
                setSlotForm((prev) => (prev ? { ...prev, profile: val } : prev))
              }
            />
            {drawerDuplicateProfile && (
              <small className="sfield-error text-fail">
                {currentAction === "enqueue_pr"
                  ? t("PR review workflows must use distinct agent profiles across all stages.")
                  : t("Stage 1 passes must each use a distinct agent profile.")}
              </small>
            )}
            {drawerProfileUngranted && (
              <small className="sfield-error text-fail">
                {t("This profile does not have access to this private project. Grant it in Team & Access or choose a granted profile.")}
              </small>
            )}
            {!drawerProfileUngranted && privateAgentGrants !== null && eligibleActiveProfiles.length === 0 && (
              <small className="sfield-error text-fail">
                {t("No active workspace agent profiles are granted access to this private project yet.")}
              </small>
            )}
            {canManage &&
              onOpenTeamAccess &&
              (drawerProfileUngranted ||
                (privateAgentGrants !== null && eligibleActiveProfiles.length === 0)) && (
                <div>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      setDrawerTarget(null);
                      setSlotForm(null);
                      onOpenTeamAccess();
                    }}
                  >
                    {t("Manage agent access")}
                  </button>
                </div>
              )}
          </div>

          {currentAction === "enqueue_pr" && (
            <div className="sfield">
              <span className="sfield-label">{t("Evidence kind")}</span>
              <Select
                aria-label={t("Evidence kind")}
                value={slotForm.evidence_kind}
                disabled={!canManage}
                options={EVIDENCE_KIND_OPTIONS.map((opt) => ({
                  value: opt.value,
                  label: t(opt.label),
                }))}
                onChange={(val) =>
                  setSlotForm((prev) =>
                    prev ? { ...prev, evidence_kind: val as ReviewWorkflowEvidenceKind } : prev,
                  )
                }
              />
            </div>
          )}

          <label className="sfield" htmlFor={`${baseId}-brief`}>
            <span className="sfield-label">{t("Review brief")}</span>
            <textarea
              id={`${baseId}-brief`}
              className="field"
              rows={4}
              maxLength={MAX_BRIEF_LENGTH}
              value={slotForm.brief}
              disabled={!canManage}
              placeholder={t("Describe what this reviewer must verify before passing.")}
              onChange={(e) =>
                setSlotForm((prev) => (prev ? { ...prev, brief: e.target.value } : prev))
              }
            />
          </label>

          <div className="prw-drawer-footer">
            {canManage && drawerTarget.mode === "edit" && (
              <button
                type="button"
                className="btn btn-sm btn-danger"
                onClick={removeDrawerSlot}
              >
                {t("Remove pass")}
              </button>
            )}
            <div className="prw-drawer-footer-right">
              <button
                type="button"
                className="btn btn-sm btn-ghost"
                onClick={() => {
                  setDrawerTarget(null);
                  setSlotForm(null);
                }}
              >
                {canManage ? t("Cancel") : t("Close")}
              </button>
              {canManage && (
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  disabled={!drawerFormValid}
                  onClick={applyDrawerSlot}
                >
                  {t("Apply")}
                </button>
              )}
            </div>
          </div>
        </SettingsDrawer>
      )}
    </section>
  );
}
