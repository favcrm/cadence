import { useId, type Dispatch, type SetStateAction } from "react";
import { useLocale } from "../../lib/locale";
import type {
  ProjectReviewWorkflow,
  ProjectReviewWorkflowProfile,
  ReviewWorkflowAction,
  ReviewWorkflowEvidenceKind,
} from "../../lib/types";
import Select from "../../ui/Select";
import SettingsDrawer from "../settings/SettingsDrawer";
import {
  MAX_BRIEF_LENGTH,
  SLOT_KEY_PATTERN,
  type PresetWorkflowDefaults,
} from "./reviewWorkflowModel";

export type DrawerTarget =
  | { mode: "new"; defaultStage: number }
  | { mode: "edit"; stageIndex: number; slotIndex: number };

export type SlotForm = {
  stageIndex: number;
  key: string;
  profile: string;
  evidence_kind: ReviewWorkflowEvidenceKind;
  brief: string;
};

export const EVIDENCE_KIND_OPTIONS: ReadonlyArray<{
  value: ReviewWorkflowEvidenceKind;
  label: string;
}> = [
  { value: "general", label: "General review" },
  { value: "standards", label: "Code standards" },
  { value: "spec-security", label: "Spec & security" },
];

export function evidenceKindLabel(kind: ReviewWorkflowEvidenceKind): string {
  return EVIDENCE_KIND_OPTIONS.find((item) => item.value === kind)?.label ?? kind;
}

export interface ReviewPassDrawerProps {
  drawerTarget: DrawerTarget;
  slotForm: SlotForm;
  setSlotForm: Dispatch<SetStateAction<SlotForm | null>>;
  draft: ProjectReviewWorkflow | null;
  currentAction: ReviewWorkflowAction;
  canManage: boolean;
  presetDefaults: PresetWorkflowDefaults;
  activeProfiles: readonly ProjectReviewWorkflowProfile[];
  eligibleActiveProfiles: readonly ProjectReviewWorkflowProfile[];
  profileById: ReadonlyMap<string, ProjectReviewWorkflowProfile>;
  privateAgentGrants: ReadonlySet<string> | null;
  onOpenTeamAccess?: () => void;
  onClose: () => void;
  onApply: () => void;
  onRemove: () => void;
}

export function ReviewPassDrawer({
  drawerTarget,
  slotForm,
  setSlotForm,
  draft,
  currentAction,
  canManage,
  presetDefaults,
  activeProfiles,
  eligibleActiveProfiles,
  profileById,
  privateAgentGrants,
  onOpenTeamAccess,
  onClose,
  onApply,
  onRemove,
}: ReviewPassDrawerProps) {
  const { t } = useLocale();
  const baseId = useId();

  const activeStageOneIds = draft?.stages[0]?.slots.map((s) => s.profile) ?? [];
  const allWorkflowProfileEntries =
    draft?.stages.flatMap((stage, sIdx) =>
      stage.slots.map((slot, slIdx) => ({ sIdx, slIdx, profile: slot.profile })),
    ) ?? [];
  const drawerDuplicateProfile = Boolean(
    slotForm.profile &&
      (currentAction === "enqueue_pr"
        ? allWorkflowProfileEntries.some(
            (entry) =>
              !(
                drawerTarget.mode === "edit" &&
                drawerTarget.stageIndex === entry.sIdx &&
                drawerTarget.slotIndex === entry.slIdx
              ) && entry.profile === slotForm.profile,
          )
        : slotForm.stageIndex === 0 &&
          activeStageOneIds.some(
            (profileId, idx) =>
              !(
                drawerTarget.mode === "edit" &&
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
              drawerTarget.mode === "edit" &&
              drawerTarget.stageIndex === sIdx &&
              drawerTarget.slotIndex === slIdx
            ),
        )
        .map((s) => s.key.trim()),
    ),
  );

  const slotKeyValid = SLOT_KEY_PATTERN.test(slotForm.key.trim());
  const slotKeyUnique = !existingSlotKeys.has(slotForm.key.trim());
  const slotBriefValid =
    slotForm.brief.trim().length > 0 && slotForm.brief.length <= MAX_BRIEF_LENGTH;
  const drawerFormValid = Boolean(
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
    if (slotForm.profile && !base.some((opt) => opt.value === slotForm.profile)) {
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
      slotForm.profile &&
      !privateAgentGrants.has(slotForm.profile),
  );

  return (
    <SettingsDrawer
      title={
        drawerTarget.mode === "new"
          ? t("Add review pass")
          : canManage
            ? t("Edit review pass")
            : t("Review pass details")
      }
      onClose={onClose}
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
                  onClose();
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
            onClick={onRemove}
          >
            {t("Remove pass")}
          </button>
        )}
        <div className="prw-drawer-footer-right">
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            onClick={onClose}
          >
            {canManage ? t("Cancel") : t("Close")}
          </button>
          {canManage && (
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={!drawerFormValid}
              onClick={onApply}
            >
              {t("Apply")}
            </button>
          )}
        </div>
      </div>
    </SettingsDrawer>
  );
}
