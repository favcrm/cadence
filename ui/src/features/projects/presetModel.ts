import type { ProjectPreset } from "../../lib/types";

export interface CustomFieldSpec {
  key: string;
  label: string;
  placeholder: string;
}

export interface PresetPresentation {
  preset: ProjectPreset | "default";
  isBusiness: boolean;
  /** Noun used for a single work item (Software keeps legacy "issue" for test parity). */
  itemNoun: string;
  itemPlural: string;
  newButtonLabel: string;
  activityTabLabel: string;
  defaultFinancialsEnabled: boolean;
  columns: {
    backlog: string;
    ready: string;
    doing: string;
    review: string;
    done: string;
  };
  priorities: Record<string, string>;
  workTypes: readonly string[];
  customFields: readonly CustomFieldSpec[];
}

const LEGACY_SOFTWARE: PresetPresentation = {
  preset: "software",
  isBusiness: false,
  itemNoun: "issue",
  itemPlural: "issues",
  newButtonLabel: "New issue",
  activityTabLabel: "Timeline",
  defaultFinancialsEnabled: false,
  columns: {
    backlog: "Backlog",
    ready: "Ready",
    doing: "Doing",
    review: "Review",
    done: "Done",
  },
  priorities: { P0: "P0", P1: "P1", P2: "P2", P3: "P3" },
  workTypes: ["task", "bug", "feature", "chore"],
  customFields: [],
};

const BUSINESS_PRIORITIES: Record<string, string> = {
  P0: "Urgent",
  P1: "High",
  P2: "Normal",
  P3: "Low",
};

const PRESET_MAP: Record<ProjectPreset, PresetPresentation> = {
  software: LEGACY_SOFTWARE,
  general: {
    preset: "general",
    isBusiness: true,
    itemNoun: "task",
    itemPlural: "tasks",
    newButtonLabel: "New task",
    activityTabLabel: "Activity",
    defaultFinancialsEnabled: false,
    columns: {
      backlog: "Inbox",
      ready: "Planned",
      doing: "In Progress",
      review: "Needs Review",
      done: "Done",
    },
    priorities: BUSINESS_PRIORITIES,
    workTypes: ["task", "deliverable", "review", "decision"],
    customFields: [
      { key: "stakeholder", label: "Stakeholder", placeholder: "e.g. Ops Lead" },
    ],
  },
  client_delivery: {
    preset: "client_delivery",
    isBusiness: true,
    itemNoun: "deliverable",
    itemPlural: "deliverables",
    newButtonLabel: "New deliverable",
    activityTabLabel: "Activity",
    defaultFinancialsEnabled: true,
    columns: {
      backlog: "Scoped",
      ready: "Scheduled",
      doing: "In Progress",
      review: "Client Review",
      done: "Signed Off",
    },
    priorities: BUSINESS_PRIORITIES,
    workTypes: ["deliverable", "workshop", "milestone", "change_request"],
    customFields: [
      { key: "client_contact", label: "Client contact", placeholder: "e.g. Sarah Chen" },
      { key: "billing_milestone", label: "Billing milestone", placeholder: "e.g. M2 Handover" },
    ],
  },
  marketing: {
    preset: "marketing",
    isBusiness: true,
    itemNoun: "task",
    itemPlural: "tasks",
    newButtonLabel: "New task",
    activityTabLabel: "Activity",
    defaultFinancialsEnabled: true,
    columns: {
      backlog: "Briefs",
      ready: "Scheduled",
      doing: "In Production",
      review: "Needs Approval",
      done: "Published",
    },
    priorities: BUSINESS_PRIORITIES,
    workTypes: ["campaign", "content", "creative", "launch"],
    customFields: [
      { key: "channel", label: "Channel", placeholder: "e.g. Instagram, Paid Search" },
      { key: "campaign", label: "Campaign", placeholder: "e.g. Q3 Brand Refresh" },
    ],
  },
  design: {
    preset: "design",
    isBusiness: true,
    itemNoun: "deliverable",
    itemPlural: "deliverables",
    newButtonLabel: "New deliverable",
    activityTabLabel: "Activity",
    defaultFinancialsEnabled: true,
    columns: {
      backlog: "Brief",
      ready: "Concept",
      doing: "In Design",
      review: "Client Critique",
      done: "Approved",
    },
    priorities: BUSINESS_PRIORITIES,
    workTypes: ["concept", "brand_asset", "mockup", "print_pack"],
    customFields: [
      { key: "format", label: "Format", placeholder: "e.g. Figma, Print PDF" },
      { key: "revision_round", label: "Revision round", placeholder: "e.g. Round 2" },
    ],
  },
  construction: {
    preset: "construction",
    isBusiness: true,
    itemNoun: "site task",
    itemPlural: "site tasks",
    newButtonLabel: "New site task",
    activityTabLabel: "Activity",
    defaultFinancialsEnabled: true,
    columns: {
      backlog: "Scoped",
      ready: "Permitted",
      doing: "On Site",
      review: "Inspection",
      done: "Handed Over",
    },
    priorities: BUSINESS_PRIORITIES,
    workTypes: ["site_work", "inspection", "subcontract", "variation"],
    customFields: [
      { key: "zone", label: "Site zone", placeholder: "e.g. Floor 3, Lobby" },
      { key: "trade", label: "Trade", placeholder: "e.g. Electrical, Joinery" },
      { key: "cost_code", label: "Cost code", placeholder: "e.g. CC-02" },
    ],
  },
  operations: {
    preset: "operations",
    isBusiness: true,
    itemNoun: "task",
    itemPlural: "tasks",
    newButtonLabel: "New task",
    activityTabLabel: "Activity",
    defaultFinancialsEnabled: false,
    columns: {
      backlog: "Intake",
      ready: "Queued",
      doing: "In Progress",
      review: "Verification",
      done: "Closed",
    },
    priorities: BUSINESS_PRIORITIES,
    workTypes: ["sop", "compliance", "audit", "vendor_ops"],
    customFields: [
      { key: "department", label: "Department", placeholder: "e.g. Finance, HR" },
    ],
  },
};

/**
 * Resolve presentation metadata for a project preset.
 * When `preset` is unset or `"software"`, returns legacy engineering labels so
 * existing software boards and tests stay unchanged.
 */
export function presetPresentation(preset?: string | null): PresetPresentation {
  if (!preset || preset === "software") return LEGACY_SOFTWARE;
  if (preset in PRESET_MAP) {
    return PRESET_MAP[preset as ProjectPreset];
  }
  return LEGACY_SOFTWARE;
}

export function formatPriorityLabel(priority: string | null | undefined, preset?: string | null): string {
  if (!priority) return "";
  const map = presetPresentation(preset).priorities;
  return map[priority] ?? priority;
}
