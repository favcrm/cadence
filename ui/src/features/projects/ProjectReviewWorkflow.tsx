import { useEffect, useId, useMemo, useState } from "react";
import { api } from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { useLocale } from "../../lib/locale";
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
import {
  SLOT_KEY_PATTERN,
  buildReviewWorkflowPayload,
  canUseEnqueuePr,
  cloneWorkflow,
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

export function ProjectReviewWorkflow({
  project,
  preset,
  archived = false,
  onToast,
}: {
  project: string;
  preset?: string | null;
  archived?: boolean;
  onToast: (text: string) => void;
}) {
  const { t } = useLocale();
  const baseId = useId();
  const resource = resources.projectReviewWorkflow(project);
  const state = useQuery(resource);

  const [draft, setDraft] = useState<ProjectReviewWorkflowConfig | null>(null);
  const [syncedSignature, setSyncedSignature] = useState<string>("");
  const [drawerTarget, setDrawerTarget] = useState<DrawerTarget | null>(null);
  const [slotForm, setSlotForm] = useState<SlotForm | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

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
    if (serverSignature !== syncedSignature) {
      setDraft(cloneWorkflow(readyData.review_workflow));
      setSyncedSignature(serverSignature);
      setSaveError(null);
      setDrawerTarget(null);
      setSlotForm(null);
    }
  }, [readyData, serverSignature, syncedSignature]);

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
      <section className="panel ps-card" aria-label={t("Review & Delivery")}>
        <p className="text-label text-ink-500 m-0">{t("Loading review workflow…")}</p>
      </section>
    );
  }

  if (state.status === "failed") {
    const msg = state.error ?? t("Could not load review workflow.");
    return (
      <section className="panel ps-card" aria-label={t("Review & Delivery")}>
        <h2 className="text-section text-ink-100 font-semibold">{t("Review & Delivery")}</h2>
        <p className="text-label text-bad m-0" role="alert">{msg}</p>
        <div>
          <button type="button" className="btn btn-sm btn-ghost" onClick={() => void resource.refresh()}>
            {t("Retry")}
          </button>
        </div>
      </section>
    );
  }

  if (!readyData) {
    return (
      <section className="panel ps-card" aria-label={t("Review & Delivery")}>
        <h2 className="text-section text-ink-100 font-semibold">{t("Review & Delivery")}</h2>
        <p className="text-label text-ink-500 m-0">
          {t("Review workflow settings are not available on this workspace yet.")}
        </p>
      </section>
    );
  }

  const data = readyData;
  const canManage = data.can_manage && !archived;
  const dirty = isWorkflowDirty(draft, savedWorkflow);
  const prEligible = canUseEnqueuePr({ repos: data.repos, delivery: data.delivery });
  const validation = validateWorkflowDraft(draft, {
    repos: data.repos,
    delivery: data.delivery,
    profiles: data.profiles,
  });
  const duplicateProfileSet = new Set(validation.duplicateStageOneProfiles);

  const openNewSlotDrawer = (defaultStage: number) => {
    const existingStageOneIds = new Set(
      (draft?.stages[0]?.slots ?? []).map((slot) => slot.profile).filter(Boolean),
    );
    const preferredProfile =
      (defaultStage === 0
        ? activeProfiles.find((p) => !existingStageOneIds.has(p.id))
        : activeProfiles[0]) ??
      activeProfiles[0] ??
      profiles[0];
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
    setSaveError(null);
    setDraft((prev) => {
      if (!prev) {
        const seeded = presetSuggestedWorkflow(preset, profiles, {
          repos: data.repos,
          delivery: data.delivery,
        });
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
    setSaveError(null);
    setDraft(
      presetSuggestedWorkflow(preset, profiles, {
        repos: data.repos,
        delivery: data.delivery,
      }),
    );
  };

  const applyDrawerSlot = () => {
    if (!canManage || !slotForm || !drawerTarget) return;
    const targetAction: ReviewWorkflowAction =
      draft?.action ?? (presetDefaults.defaultAction === "enqueue_pr" && prEligible ? "enqueue_pr" : "accept_artifact");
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
    setSaving(true);
    setSaveError(null);
    try {
      const payload = buildReviewWorkflowPayload(draft);
      const updated = await api.saveProjectReviewWorkflow(project, {
        expected_revision: data.revision,
        review_workflow: payload,
      });
      resources.projectReviewWorkflow(project).write(() => updated);
      setDraft(cloneWorkflow(updated.review_workflow));
      setSyncedSignature(
        `${updated.project}:${updated.revision ?? "none"}:${JSON.stringify(updated.review_workflow)}`,
      );
      onToast(t("Review workflow saved."));
    } catch (error) {
      if (error instanceof ApiError && error.status === 409) {
        setSaveError(t("Workflow changed elsewhere. Reloading the latest revision…"));
        void resources.projectReviewWorkflow(project).refresh();
      } else {
        setSaveError(error instanceof Error ? error.message : t("Could not save review workflow."));
      }
    } finally {
      setSaving(false);
    }
  };

  const handleDiscard = () => {
    setSaveError(null);
    setDraft(cloneWorkflow(savedWorkflow));
  };

  const activeStageOneIds = draft?.stages[0]?.slots.map((s) => s.profile) ?? [];
  const drawerStageOneDuplicate =
    slotForm &&
    slotForm.stageIndex === 0 &&
    slotForm.profile &&
    activeStageOneIds.some((profileId, idx) => {
      if (
        drawerTarget?.mode === "edit" &&
        drawerTarget.stageIndex === 0 &&
        idx === drawerTarget.slotIndex
      ) {
        return false;
      }
      return profileId === slotForm.profile;
    });

  const existingSlotKeys = new Set(
    (draft?.stages ?? []).flatMap((stage, sIdx) =>
      stage.slots
        .filter((_, slIdx) => !(drawerTarget?.mode === "edit" && drawerTarget.stageIndex === sIdx && drawerTarget.slotIndex === slIdx))
        .map((s) => s.key.trim()),
    ),
  );

  const slotKeyValid = slotForm ? SLOT_KEY_PATTERN.test(slotForm.key.trim()) : false;
  const slotKeyUnique = slotForm ? !existingSlotKeys.has(slotForm.key.trim()) : false;
  const drawerFormValid = Boolean(
    slotForm &&
      slotKeyValid &&
      slotKeyUnique &&
      slotForm.profile.trim().length > 0 &&
      slotForm.brief.trim().length > 0 &&
      !drawerStageOneDuplicate,
  );

  const currentAction: ReviewWorkflowAction =
    draft?.action ?? (presetDefaults.defaultAction === "enqueue_pr" && prEligible ? "enqueue_pr" : "accept_artifact");

  return (
    <section className="panel ps-card" aria-label={t("Review & Delivery")}>
      <div className="prw-head">
        <div>
          <h2 className="text-section text-ink-100 font-semibold">{t("Review & Delivery")}</h2>
          <p className="text-label text-ink-500 m-0">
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
      {!archived && !data.can_manage && (
        <p className="text-label text-ink-400 m-0">
          {t("Only Workspace Owners can change this project's review workflow.")}
        </p>
      )}

      {/* Completion action card */}
      <div className="settings-rows" role="group" aria-label={t("Completion action")}>
        <div className="settings-row prw-action-row">
          <span className="settings-row-label">{t("When all passes pass")}</span>
          <div className="prw-action-choices">
            <button
              type="button"
              className={`prw-choice${currentAction === "accept_artifact" ? " is-active" : ""}`}
              disabled={!canManage}
              onClick={() => handleActionChange("accept_artifact")}
            >
              <span>{t("Accept deliverable")}</span>
              <small>{t("Best for docs, proposals, designs, and marketing assets")}</small>
            </button>
            <button
              type="button"
              className={`prw-choice${currentAction === "enqueue_pr" ? " is-active" : ""}`}
              disabled={!canManage || !prEligible}
              title={!prEligible ? t("Bind a repository and save a delivery policy first.") : undefined}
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
            <span className="settings-row-label">{t("Default rules")}</span>
            <span className="settings-row-value">
              {t("Using workspace defaults")} ({t(presetDefaults.label)})
            </span>
            {canManage && (
              <div className="prw-row-actions">
                <button type="button" className="btn btn-sm btn-primary" onClick={handleSeedPreset}>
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
                  const isDupStage1 = stageIndex === 0 && duplicateProfileSet.has(slot.profile);
                  return (
                    <div
                      key={`${stageIndex}-${slot.key}-${slotIndex}`}
                      className={`settings-row prw-slot-row${isDupStage1 ? " is-invalid" : ""}`}
                    >
                      <div className="prw-slot-main">
                        <div className="prw-slot-title">
                          <span className="font-mono text-label text-ink-100">{slot.key}</span>
                          <span className="prw-profile-badge">
                            {prof ? prof.name : slot.profile || t("Unassigned")}
                          </span>
                          {draft.action === "enqueue_pr" && slot.evidence_kind && (
                            <span className="prw-kind-pill">{slot.evidence_kind}</span>
                          )}
                          {isDupStage1 && (
                            <span className="prw-warn-pill">{t("Duplicate Stage 1 profile")}</span>
                          )}
                        </div>
                        <p className="text-micro text-ink-400 m-0 prw-slot-brief">{slot.brief}</p>
                      </div>
                      <button
                        type="button"
                        className="btn btn-sm btn-ghost"
                        onClick={() => openEditSlotDrawer(stageIndex, slotIndex)}
                      >
                        {canManage ? t("Edit") : t("View")}
                      </button>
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
            <p key={err} className="text-label text-bad m-0">
              {err}
            </p>
          ))}
        </div>
      )}

      {saveError && (
        <p className="text-label text-bad m-0" role="alert">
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

          <label className="field">
            <span>{t("Pass key")}</span>
            <input
              id={`${baseId}-key`}
              type="text"
              className="input"
              value={slotForm.key}
              disabled={!canManage}
              placeholder="e.g. standards, brand-voice, legal-check"
              onChange={(e) =>
                setSlotForm((prev) => (prev ? { ...prev, key: e.target.value } : prev))
              }
            />
            {slotForm.key.trim().length > 0 && !slotKeyValid && (
              <small className="text-bad">
                {t("Use letters, digits, '.', '_', ':', or '-' without spaces.")}
              </small>
            )}
            {slotForm.key.trim().length > 0 && slotKeyValid && !slotKeyUnique && (
              <small className="text-bad">{t("Another pass already uses this key.")}</small>
            )}
          </label>

          <div className="field">
            <span>{t("Stage")}</span>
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

          <div className="field">
            <span>{t("Agent profile")}</span>
            <Select
              aria-label={t("Agent profile")}
              value={slotForm.profile}
              disabled={!canManage || activeProfiles.length === 0}
              placeholder={activeProfiles.length === 0 ? t("No active profiles") : t("Choose agent profile")}
              options={activeProfiles.map((p) => ({
                value: p.id,
                label: `${p.name} (${p.role})`,
              }))}
              onChange={(val) =>
                setSlotForm((prev) => (prev ? { ...prev, profile: val } : prev))
              }
            />
            {drawerStageOneDuplicate && (
              <small className="text-bad">
                {t("Stage 1 passes must each use a distinct agent profile.")}
              </small>
            )}
          </div>

          {currentAction === "enqueue_pr" && (
            <div className="field">
              <span>{t("Evidence kind")}</span>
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

          <label className="field">
            <span>{t("Review brief")}</span>
            <textarea
              id={`${baseId}-brief`}
              className="textarea"
              rows={4}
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
                className="btn btn-sm btn-ghost text-bad"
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
