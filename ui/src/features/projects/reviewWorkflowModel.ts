import type {
  ProjectAssignedReviews,
  ProjectPreset,
  ProjectReviewWorkflow,
  ProjectReviewWorkflowProfile,
  ReviewWorkflowAction,
  ReviewWorkflowEvidenceKind,
  ReviewWorkflowSlot,
} from "../../lib/types";

export interface PresetSlotTemplate {
  key: string;
  label: string;
  evidence_kind?: ReviewWorkflowEvidenceKind;
  brief: string;
}

export interface PresetWorkflowDefaults {
  label: string;
  defaultAction: ReviewWorkflowAction;
  starterSlots: PresetSlotTemplate[];
  suggestions: PresetSlotTemplate[];
}

export const SLOT_KEY_PATTERN = /^[A-Za-z0-9._:-]{1,200}$/;
export const MAX_BRIEF_LENGTH = 16 * 1024;

const SOFTWARE_SLOTS: PresetSlotTemplate[] = [
  {
    key: "standards",
    label: "Code standards & architecture",
    evidence_kind: "standards",
    brief: "Verify coding conventions, modularity, naming, tests, and adherence to repository standards.",
  },
  {
    key: "spec-security",
    label: "Spec & security review",
    evidence_kind: "spec-security",
    brief: "Verify ticket acceptance criteria, auth/input validation boundaries, fail-closed defaults, and security hygiene.",
  },
];

const SOFTWARE_SUGGESTIONS: PresetSlotTemplate[] = [
  {
    key: "code-refactor",
    label: "Refactor & simplicity",
    evidence_kind: "standards",
    brief: "Check diff for unnecessary duplication, dead code, and opportunities to simplify without widening scope.",
  },
  {
    key: "qa-verification",
    label: "QA verification",
    evidence_kind: "general",
    brief: "Verify end-to-end behavior, edge cases, and reproducible evidence against acceptance criteria.",
  },
  {
    key: "security-audit",
    label: "Deep security audit",
    evidence_kind: "spec-security",
    brief: "Inspect privilege boundaries, secrets handling, injection risks, and fail-closed enforcement.",
  },
];

const CLIENT_DELIVERY_SLOTS: PresetSlotTemplate[] = [
  {
    key: "content-accuracy",
    label: "Content accuracy",
    evidence_kind: "general",
    brief: "Verify facts, numbers, deliverables, and scope commitments against client requirements.",
  },
  {
    key: "client-tone",
    label: "Client tone & readiness",
    evidence_kind: "general",
    brief: "Check executive clarity, professionalism, formatting, and readiness to share externally.",
  },
];

const CLIENT_DELIVERY_SUGGESTIONS: PresetSlotTemplate[] = [
  {
    key: "legal-compliance",
    label: "Legal & compliance",
    evidence_kind: "spec-security",
    brief: "Check contractual terms, confidentiality obligations, and compliance statements.",
  },
  {
    key: "pricing-check",
    label: "Pricing & scope check",
    evidence_kind: "general",
    brief: "Verify line items, rates, timelines, and payment milestones match approved commercial terms.",
  },
  {
    key: "brand-check",
    label: "Brand consistency",
    evidence_kind: "standards",
    brief: "Confirm visual identity, templates, and typography match brand guidelines.",
  },
];

const MARKETING_SLOTS: PresetSlotTemplate[] = [
  {
    key: "brand-voice",
    label: "Brand voice & messaging",
    evidence_kind: "standards",
    brief: "Verify positioning, voice consistency, headline punch, and audience fit.",
  },
  {
    key: "fact-check",
    label: "Claims & fact check",
    evidence_kind: "spec-security",
    brief: "Verify product claims, metrics, links, and attributions are accurate and substantiated.",
  },
];

const MARKETING_SUGGESTIONS: PresetSlotTemplate[] = [
  {
    key: "seo-check",
    label: "SEO & discoverability",
    evidence_kind: "general",
    brief: "Review metadata, structure, internal links, and keyword clarity.",
  },
  {
    key: "legal-disclaimer",
    label: "Disclaimers & rights",
    evidence_kind: "spec-security",
    brief: "Check image rights, trademark usage, and required regulatory disclosures.",
  },
  {
    key: "design-qa",
    label: "Design QA",
    evidence_kind: "general",
    brief: "Check typography, hierarchy, contrast, and responsive layout across screen sizes.",
  },
];

const OPERATIONS_SLOTS: PresetSlotTemplate[] = [
  {
    key: "process-check",
    label: "Process & completeness",
    evidence_kind: "standards",
    brief: "Verify SOP steps, owners, dependencies, and rollback instructions are complete.",
  },
  {
    key: "risk-signoff",
    label: "Operational risk sign-off",
    evidence_kind: "spec-security",
    brief: "Check operational impact, access boundaries, and blast-radius safeguards.",
  },
];

const OPERATIONS_SUGGESTIONS: PresetSlotTemplate[] = [
  {
    key: "budget-check",
    label: "Budget & cost check",
    evidence_kind: "general",
    brief: "Confirm resource estimates, vendor costs, and approvals are documented.",
  },
  {
    key: "compliance-review",
    label: "Compliance review",
    evidence_kind: "spec-security",
    brief: "Verify policy retention, audit logging, and security controls.",
  },
];

const GENERAL_SLOTS: PresetSlotTemplate[] = [
  {
    key: "peer-review",
    label: "Peer review",
    evidence_kind: "general",
    brief: "Check clarity, completeness, accuracy, and whether the deliverable satisfies the ticket.",
  },
];

const GENERAL_SUGGESTIONS: PresetSlotTemplate[] = [
  {
    key: "quality-check",
    label: "Quality check",
    evidence_kind: "standards",
    brief: "Review structure, consistency, and polish before sign-off.",
  },
  {
    key: "fact-check",
    label: "Fact check",
    evidence_kind: "general",
    brief: "Verify claims, references, and supporting evidence.",
  },
  {
    key: "final-signoff",
    label: "Final sign-off",
    evidence_kind: "general",
    brief: "Confirm all feedback is resolved and the deliverable is ready for approval.",
  },
];

const DESIGN_SLOTS: PresetSlotTemplate[] = [
  {
    key: "visual-direction",
    label: "Visual direction & brand",
    evidence_kind: "standards",
    brief: "Check visual hierarchy, brand typography, spacing, and alignment with the creative brief.",
  },
  {
    key: "client-readiness",
    label: "Client presentation readiness",
    evidence_kind: "general",
    brief: "Confirm mockups, export specs, and notes are ready for client critique and sign-off.",
  },
];

const CONSTRUCTION_SLOTS: PresetSlotTemplate[] = [
  {
    key: "site-inspection",
    label: "Site & safety inspection",
    evidence_kind: "spec-security",
    brief: "Verify drawings, site photos, material specs, and safety compliance before handover.",
  },
  {
    key: "cost-variation-check",
    label: "Cost & variation check",
    evidence_kind: "general",
    brief: "Confirm trade scope, cost codes, and variation orders match approved commercial terms.",
  },
];

export function normalizePreset(preset: string | null | undefined): ProjectPreset {
  if (
    preset === "software" ||
    preset === "client_delivery" ||
    preset === "marketing" ||
    preset === "design" ||
    preset === "construction" ||
    preset === "operations" ||
    preset === "general"
  ) {
    return preset;
  }
  return "general";
}

export function presetWorkflowDefaults(preset: string | null | undefined): PresetWorkflowDefaults {
  switch (normalizePreset(preset)) {
    case "design":
      return {
        label: "Design & Creative",
        defaultAction: "accept_artifact",
        starterSlots: DESIGN_SLOTS,
        suggestions: GENERAL_SUGGESTIONS,
      };
    case "construction":
      return {
        label: "Construction & Fit-Out",
        defaultAction: "accept_artifact",
        starterSlots: CONSTRUCTION_SLOTS,
        suggestions: OPERATIONS_SUGGESTIONS,
      };
    case "software":
      return {
        label: "Software engineering",
        defaultAction: "enqueue_pr",
        starterSlots: SOFTWARE_SLOTS,
        suggestions: SOFTWARE_SUGGESTIONS,
      };
    case "client_delivery":
      return {
        label: "Client delivery",
        defaultAction: "accept_artifact",
        starterSlots: CLIENT_DELIVERY_SLOTS,
        suggestions: CLIENT_DELIVERY_SUGGESTIONS,
      };
    case "marketing":
      return {
        label: "Marketing",
        defaultAction: "accept_artifact",
        starterSlots: MARKETING_SLOTS,
        suggestions: MARKETING_SUGGESTIONS,
      };
    case "operations":
      return {
        label: "Operations",
        defaultAction: "accept_artifact",
        starterSlots: OPERATIONS_SLOTS,
        suggestions: OPERATIONS_SUGGESTIONS,
      };
    case "general":
    default:
      return {
        label: "General",
        defaultAction: "accept_artifact",
        starterSlots: GENERAL_SLOTS,
        suggestions: GENERAL_SUGGESTIONS,
      };
  }
}

export function canUseEnqueuePr(context: {
  repos: readonly string[];
  delivery: string | null;
  assigned_reviews?: ProjectAssignedReviews | null;
}): boolean {
  return (
    context.repos.length > 0 &&
    context.delivery != null &&
    (context.assigned_reviews === undefined || context.assigned_reviews != null)
  );
}

export function hasPrDeliveryBindings(context: {
  repos: readonly string[];
  delivery: string | null;
  assigned_reviews?: ProjectAssignedReviews | null;
}): boolean {
  return (
    context.repos.length > 0 ||
    context.delivery != null ||
    context.assigned_reviews != null
  );
}

export function presetSuggestedWorkflow(
  preset: string | null | undefined,
  profiles: readonly ProjectReviewWorkflowProfile[],
  context: {
    repos: readonly string[];
    delivery: string | null;
    assigned_reviews?: ProjectAssignedReviews | null;
  },
): ProjectReviewWorkflow {
  const defaults = presetWorkflowDefaults(preset);
  const activeProfiles = profiles.filter((profile) => profile.status === "active");
  const pool = activeProfiles.length > 0 ? activeProfiles : profiles;
  const action: ReviewWorkflowAction =
    hasPrDeliveryBindings(context) && canUseEnqueuePr(context)
      ? "enqueue_pr"
      : defaults.defaultAction === "enqueue_pr" && canUseEnqueuePr(context)
        ? "enqueue_pr"
        : "accept_artifact";
  const starter =
    pool.length > 0 && pool.length < defaults.starterSlots.length
      ? defaults.starterSlots.slice(0, pool.length)
      : defaults.starterSlots;
  const slots: ReviewWorkflowSlot[] = starter.map((tpl, index) => {
    const picked = pool[index % Math.max(pool.length, 1)];
    const profileId = picked?.id ?? "";
    return {
      key: tpl.key,
      profile: profileId,
      brief: tpl.brief,
      ...(action === "enqueue_pr" ? { evidence_kind: tpl.evidence_kind ?? "general" } : {}),
    };
  });
  return { action, stages: [{ slots }] };
}

export function cloneWorkflow(workflow: ProjectReviewWorkflow | null): ProjectReviewWorkflow | null {
  if (!workflow) return null;
  return {
    action: workflow.action,
    stages: workflow.stages.map((stage) => ({
      slots: stage.slots.map((slot) => ({
        key: slot.key,
        profile: slot.profile,
        brief: slot.brief,
        ...(slot.evidence_kind !== undefined ? { evidence_kind: slot.evidence_kind } : {}),
      })),
    })),
  };
}

export function buildReviewWorkflowPayload(
  draft: ProjectReviewWorkflow | null,
): ProjectReviewWorkflow | null {
  if (!draft) return null;
  const stages = draft.stages
    .map((stage) => ({
      slots: stage.slots.map((slot) => {
        const cleanKey = slot.key.trim();
        const cleanProfile = slot.profile.trim();
        const cleanBrief = slot.brief.trim();
        if (draft.action === "enqueue_pr") {
          return {
            key: cleanKey,
            profile: cleanProfile,
            brief: cleanBrief,
            evidence_kind: slot.evidence_kind ?? "general",
          };
        }
        return {
          key: cleanKey,
          profile: cleanProfile,
          brief: cleanBrief,
        };
      }),
    }))
    .filter((stage) => stage.slots.length > 0);
  return {
    action: draft.action,
    stages,
  };
}

export function isWorkflowDirty(
  draft: ProjectReviewWorkflow | null,
  saved: ProjectReviewWorkflow | null,
): boolean {
  return JSON.stringify(buildReviewWorkflowPayload(draft)) !== JSON.stringify(buildReviewWorkflowPayload(saved));
}

export type TranslateFn = (key: string, params?: Record<string, string | number>) => string;

export interface WorkflowValidationResult {
  valid: boolean;
  errors: string[];
  duplicateStageOneProfiles: string[];
  duplicateWorkflowProfiles: string[];
  ungrantedProfiles: string[];
  prBlocked: boolean;
  artifactBlocked: boolean;
}

export function validateWorkflowDraft(
  draft: ProjectReviewWorkflow | null,
  context: {
    repos: readonly string[];
    delivery: string | null;
    assigned_reviews?: ProjectAssignedReviews | null;
    profiles?: readonly ProjectReviewWorkflowProfile[];
    grantedAgentIds?: ReadonlySet<string> | null;
    t?: TranslateFn;
  },
): WorkflowValidationResult {
  const tr = context.t ?? ((key: string) => key);
  if (!draft) {
    return {
      valid: true,
      errors: [],
      duplicateStageOneProfiles: [],
      duplicateWorkflowProfiles: [],
      ungrantedProfiles: [],
      prBlocked: false,
      artifactBlocked: false,
    };
  }
  const errors: string[] = [];
  const prBlocked = draft.action === "enqueue_pr" && !canUseEnqueuePr(context);
  const artifactBlocked = draft.action === "accept_artifact" && hasPrDeliveryBindings(context);
  if (prBlocked) {
    errors.push(
      tr("PR review workflows require bound repositories, a saved delivery policy, and assigned review settings first."),
    );
  }
  if (artifactBlocked) {
    errors.push(
      tr("Artifact acceptance workflows cannot be used while PR repositories, a delivery policy, or assigned review settings are configured."),
    );
  }
  if (draft.stages.length === 0) {
    errors.push(tr("Add at least one review stage with a reviewer pass, or reset to default."));
    return {
      valid: false,
      errors,
      duplicateStageOneProfiles: [],
      duplicateWorkflowProfiles: [],
      ungrantedProfiles: [],
      prBlocked,
      artifactBlocked,
    };
  }

  const activeSet = context.profiles
    ? new Set(context.profiles.filter((p) => p.status === "active").map((p) => p.id))
    : null;
  const profileNameById = new Map((context.profiles ?? []).map((p) => [p.id, p.name]));
  const grantedSet = context.grantedAgentIds ?? null;
  const ungrantedSet = new Set<string>();
  const seenKeys = new Set<string>();
  const stageOneCounts = new Map<string, number>();
  const totalCounts = new Map<string, number>();

  draft.stages.forEach((stage, stageIdx) => {
    if (stage.slots.length === 0) {
      errors.push(`${tr("Stage")} ${stageIdx + 1}: ${tr("must contain at least one reviewer pass.")}`);
    }
    stage.slots.forEach((slot) => {
      const key = slot.key.trim();
      const label = key || tr("unnamed");
      if (!SLOT_KEY_PATTERN.test(key)) {
        errors.push(`${label}: ${tr("Pass key must use 1-200 letters, digits, '.', '_', ':', or '-'.")}`);
      } else if (seenKeys.has(key)) {
        errors.push(`${label}: ${tr("Another pass already uses this key.")}`);
      } else {
        seenKeys.add(key);
      }
      const profileId = slot.profile.trim();
      if (!profileId) {
        errors.push(`${label}: ${tr("Must assign an agent profile.")}`);
      } else {
        if (activeSet && !activeSet.has(profileId)) {
          errors.push(`${label}: ${tr("References an inactive or unknown agent profile.")}`);
        } else if (grantedSet && !grantedSet.has(profileId)) {
          ungrantedSet.add(profileId);
          const profileLabel = profileNameById.get(profileId) ?? profileId;
          errors.push(
            `${label}: ${profileLabel} — ${tr("does not have access to this private project. Grant it in Team & Access or choose a granted profile.")}`,
          );
        }
        totalCounts.set(profileId, (totalCounts.get(profileId) ?? 0) + 1);
        if (stageIdx === 0) {
          stageOneCounts.set(profileId, (stageOneCounts.get(profileId) ?? 0) + 1);
        }
      }
      if (!slot.brief.trim()) {
        errors.push(`${label}: ${tr("Requires a review brief.")}`);
      } else if (slot.brief.length > MAX_BRIEF_LENGTH) {
        errors.push(`${label}: ${tr("Review brief exceeds maximum length.")}`);
      }
    });
  });

  const duplicateStageOneProfiles = Array.from(stageOneCounts.entries())
    .filter(([, count]) => count > 1)
    .map(([id]) => id);
  if (duplicateStageOneProfiles.length > 0) {
    errors.push(tr("Stage 1 parallel passes must use distinct agent profiles so reviews stay independent."));
  }

  const duplicateWorkflowProfiles =
    draft.action === "enqueue_pr"
      ? Array.from(totalCounts.entries())
          .filter(([, count]) => count > 1)
          .map(([id]) => id)
      : [];
  if (duplicateWorkflowProfiles.length > 0) {
    errors.push(tr("PR review workflows must use distinct agent profiles across all stages."));
  }

  return {
    valid: errors.length === 0,
    errors,
    duplicateStageOneProfiles,
    duplicateWorkflowProfiles,
    ungrantedProfiles: Array.from(ungrantedSet),
    prBlocked,
    artifactBlocked,
  };
}

export interface WorkflowSummary {
  configured: boolean;
  actionLabel: string;
  stageCount: number;
  slotCount: number;
  slots: Array<{ key: string; profileName: string; stage: number; evidence_kind?: ReviewWorkflowEvidenceKind }>;
}

export function summarizeWorkflow(
  workflow: ProjectReviewWorkflow | null,
  profiles: readonly ProjectReviewWorkflowProfile[],
): WorkflowSummary {
  if (!workflow) {
    return {
      configured: false,
      actionLabel: "Default workspace rules",
      stageCount: 0,
      slotCount: 0,
      slots: [],
    };
  }
  const byId = new Map(profiles.map((p) => [p.id, p]));
  const slots: WorkflowSummary["slots"] = [];
  workflow.stages.forEach((stage, stageIndex) => {
    stage.slots.forEach((slot) => {
      const prof = byId.get(slot.profile);
      slots.push({
        key: slot.key,
        profileName: prof ? prof.name : slot.profile,
        stage: stageIndex + 1,
        ...(slot.evidence_kind !== undefined ? { evidence_kind: slot.evidence_kind } : {}),
      });
    });
  });
  return {
    configured: true,
    actionLabel: workflow.action === "enqueue_pr" ? "Enqueue PR on pass" : "Accept artifact on pass",
    stageCount: workflow.stages.length,
    slotCount: slots.length,
    slots,
  };
}
