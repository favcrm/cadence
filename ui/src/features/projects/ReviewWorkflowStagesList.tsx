import { useLocale } from "../../lib/locale";
import type {
  ProjectReviewWorkflow,
  ProjectReviewWorkflowProfile,
} from "../../lib/types";
import { evidenceKindLabel } from "./ReviewPassDrawer";
import type {
  PresetWorkflowDefaults,
  WorkflowValidationResult,
} from "./reviewWorkflowModel";

export function ReviewWorkflowStagesList({
  draft,
  canManage,
  presetDefaults,
  profileById,
  duplicateProfileSet,
  ungrantedProfileSet,
  seedDisabled,
  onSeedPreset,
  onOpenNewSlot,
  onOpenEditSlot,
}: {
  draft: ProjectReviewWorkflow | null;
  canManage: boolean;
  presetDefaults: PresetWorkflowDefaults;
  profileById: ReadonlyMap<string, ProjectReviewWorkflowProfile>;
  duplicateProfileSet: ReadonlySet<string>;
  ungrantedProfileSet: ReadonlySet<string>;
  seedDisabled: boolean;
  onSeedPreset: () => void;
  onOpenNewSlot: (stageIndex: number) => void;
  onOpenEditSlot: (stageIndex: number, slotIndex: number) => void;
}) {
  const { t } = useLocale();

  if (draft === null) {
    return (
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
                disabled={seedDisabled}
                onClick={onSeedPreset}
              >
                {t("Seed preset defaults")}
              </button>
              <button
                type="button"
                className="btn btn-sm btn-ghost"
                onClick={() => onOpenNewSlot(0)}
              >
                {t("Add review pass")}
              </button>
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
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
                onClick={() => onOpenNewSlot(stageIndex)}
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
                  onClick={() => onOpenEditSlot(stageIndex, slotIndex)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      onOpenEditSlot(stageIndex, slotIndex);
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
            onClick={() => onOpenNewSlot(1)}
          >
            {t("Add Stage 2 follow-up pass")}
          </button>
        </div>
      )}
    </div>
  );
}

export function ReviewWorkflowSaveBar({
  draft,
  canManage,
  dirty,
  validation,
  saving,
  saveError,
  onDiscard,
  onSave,
}: {
  draft: ProjectReviewWorkflow | null;
  canManage: boolean;
  dirty: boolean;
  validation: WorkflowValidationResult;
  saving: boolean;
  saveError: string | null;
  onDiscard: () => void;
  onSave: () => void;
}) {
  const { t } = useLocale();

  return (
    <>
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
              onClick={onDiscard}
            >
              {t("Discard")}
            </button>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={saving || !validation.valid}
              onClick={onSave}
            >
              {saving ? t("Saving…") : t("Save workflow")}
            </button>
          </div>
        </div>
      )}
    </>
  );
}
