export interface Project {
  key: string;
  name?: string | null;
  prefix: string;
  goal?: string | null;
  preset?: string | null;
  client?: string | null;
  target_date?: string | null;
  financials_enabled?: boolean | null;
  components: string[];
  /** Declared tag vocabulary — empty accepts any well-formed tag. */
  tags?: string[];
  default_owner?: string;
  repos: { path?: string; remote?: string }[];
  issues: number;
  archived?: boolean;
  archived_at?: string | null;
  archived_by?: string | null;
}

export type ProjectPreset =
  | "general"
  | "client_delivery"
  | "marketing"
  | "design"
  | "construction"
  | "software"
  | "operations";

export interface ProjectBudgetLine {
  id: string;
  code: string;
  category: string;
  vendor_name: string;
  currency: string;
  budget_minor: number;
  approved_variation_cost_minor?: number;
  revised_budget_minor?: number;
  committed_minor: number;
  actual_minor: number;
  forecast_cost_minor?: number;
}

export interface ProjectVariation {
  id: string;
  title: string;
  cost_code: string;
  revenue_delta_minor: number;
  cost_delta_minor: number;
  status: "pending" | "approved" | "rejected";
  task_id?: string | null;
  wiki_path?: string | null;
  artifact_id?: string | null;
  approved_by?: string | null;
  approved_at?: string | null;
}

export interface ProjectQuotation {
  id: string;
  direction: "client_quote" | "vendor_quote";
  title: string;
  vendor_name: string;
  trade: string;
  cost_code: string;
  template_name: string;
  amount_minor: number;
  status: string;
  note: string;
  task_id?: string | null;
  wiki_path?: string | null;
  artifact_id?: string | null;
}

export interface ProjectInvoiceBill {
  id: string;
  direction: "client_invoice" | "vendor_bill";
  title: string;
  vendor_name: string;
  cost_code: string;
  milestone_id?: string | null;
  amount_minor: number;
  due_date: string;
  status: string;
  po_match: boolean;
  verified_match: boolean;
  flag_note: string;
  accounting_doc_ref?: string | null;
  task_id?: string | null;
  wiki_path?: string | null;
  artifact_id?: string | null;
}

export interface ProjectVendor {
  id: string;
  name: string;
  trade: string;
  contact_name: string;
  payment_terms: string;
  accounting_contact_ref: string;
  committed_minor: number;
  paid_minor: number;
}

export interface ProjectShareLink {
  id: string;
  task_id: string;
  kind: "client_signoff" | "vendor_upload";
  version: number;
  status: "active" | "revoked";
  created_by: string;
  created_at: string;
}

export interface ProjectFinancialsSummary {
  project: string;
  currency: string;
  kpis: {
    contract_minor: number;
    budget_minor: number;
    committed_minor: number;
    actual_minor: number;
    billed_minor: number;
    collected_minor?: number;
    paid_minor?: number;
    forecast_margin_pct: number;
    pending_variations: number;
    pending_bills: number;
  };
  budget_lines: ProjectBudgetLine[];
  variations: ProjectVariation[];
  quotations: ProjectQuotation[];
  invoices_bills: ProjectInvoiceBill[];
  vendors: ProjectVendor[];
  share_links: ProjectShareLink[];
}

export type ReviewWorkflowEvidenceKind = "standards" | "spec-security" | "general";

export type ReviewWorkflowAction = "enqueue_pr" | "accept_artifact";

export interface ReviewWorkflowSlot {
  key: string;
  profile: string;
  brief: string;
  evidence_kind?: ReviewWorkflowEvidenceKind;
}

export interface ReviewWorkflowStage {
  slots: ReviewWorkflowSlot[];
}

export interface ProjectReviewWorkflow {
  stages: ReviewWorkflowStage[];
  action: ReviewWorkflowAction;
}

export interface ProjectAssignedReviews {
  overridable_slots: string[];
  default_profile?: string;
}

export interface ProjectReviewWorkflowProfile {
  id: string;
  name: string;
  role: string;
  status: string;
}

export interface ProjectReviewWorkflowResponse {
  state: "recorded" | "not_stored";
  project: string;
  revision: number | null;
  repos: string[];
  delivery: string | null;
  assigned_reviews: ProjectAssignedReviews | null;
  review_workflow: ProjectReviewWorkflow | null;
  profiles: ProjectReviewWorkflowProfile[];
  my_role: "workspace_owner" | "owner" | "member" | "viewer";
  can_manage: boolean;
}

export type ProjectReviewWorkflowLookup =
  | ProjectReviewWorkflowResponse
  | { state: "unsupported"; project: string };

export interface SaveProjectReviewWorkflowInput {
  expected_revision: number | null;
  review_workflow: ProjectReviewWorkflow | null;
  assigned_reviews?: ProjectAssignedReviews | null;
}

export interface CreateProjectInput {
  name?: string;
  key?: string;
  prefix?: string;
  goal?: string;
  preset?: ProjectPreset;
  client?: string;
  target_date?: string;
  financials_enabled?: boolean;
  visibility?: "workspace-visible" | "private";
  repo?: string;
}

export interface CreateProjectResponse {
  project: Omit<Project, "issues"> & { issues?: number };
  visibility?: "workspace-visible" | "private";
  duplicate?: boolean;
}

export interface UpdateProjectInput {
  name?: string;
  goal?: string | null;
  preset?: ProjectPreset | "" | null;
  client?: string | null;
  target_date?: string | null;
  financials_enabled?: boolean;
}

export interface UpdateProjectResponse {
  project: Project;
}

export interface ProjectLifecycle {
  archive_capability?: string;
  project: string;
  archived: boolean;
  revision: number;
  archived_at: string | null;
  archived_by: string | null;
  changed_at: string | null;
  changed_by: string | null;
  blockers: string[];
}

export interface ArchivedProjectsPayload {
  archive_supported: boolean;
  projects: Project[];
}

export type ContextRole = "pm" | "dev" | "qa" | "devops";

export interface ProjectContextDocument {
  id: string;
  kind: string;
  path: string;
  title: string;
  required: boolean;
  selected: boolean;
  selection_reason: string;
  state: string;
  reason?: string;
  bytes?: number;
  excerpt?: string;
  truncated?: boolean;
}

export interface ProjectContext {
  project: string;
  state: string;
  manifest: {
    path: string;
    state: string;
    revision?: string;
    entry_count?: number;
    entries_omitted?: number;
    errors: string[];
  };
  snapshot: {
    head_revision?: string;
    expected_revision?: string;
    revision_state: string;
    dirty: boolean | null;
    dirty_truncated: boolean;
    repo_identity?: string;
    error?: string;
  };
  documents: ProjectContextDocument[];
  memories: {
    included: { id: string; kind: string; confidence: string; verified_at?: string }[];
    lessons: string;
    withheld: { id: string; status: string; reason: string }[];
    withheld_total: number;
    withheld_omitted: number;
    load_errors: string[];
    load_errors_total: number;
    load_errors_omitted: number;
    matched_total: number;
  };
  limits: {
    max_manifest_bytes: number;
    max_manifest_entries: number;
    max_path_bytes: number;
    max_title_bytes: number;
    max_document_bytes: number;
    max_excerpt_bytes: number;
    max_git_output_bytes: number;
    max_memory_entries: number;
    max_memory_lesson_bytes: number;
    max_response_bytes: number;
    response_truncated: boolean;
    response_excerpt_reductions: number;
  };
}

/** CAD-2240: `GET /api/projects/<key>/timeline` on a hosted board
 *  (`hosted-cadence-project-timeline.v1`), newest first. */
export type TimelineKind = "created" | "status" | "owner" | "claim" | "comment" | "message" | "review";
export interface TimelineEvent {
  id: string;
  at: string;
  kind: TimelineKind;
  ticket: string;
  title: string;
  actor: { name: string; kind: "member" | "agent" | "system" } | null;
  from: string | null;
  to: string | null;
  landed: boolean;
  text: string | null;
  to_role: string | null;
  decision: string | null;
  open: boolean;
  open_days: number | null;
}
export interface ProjectTimeline {
  version: string;
  project: string;
  recording_since: string | null;
  events: TimelineEvent[];
  next_before: string | null;
  truncated: boolean;
}
