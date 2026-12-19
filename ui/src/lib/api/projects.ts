import { sessionHeaders } from "../sessionKey";
import { privateFetch, usingPrivateOperation } from "../privateSession";
import { get, patch, post, put, unwrapPostJson } from "./http";
import type {
  ArchivedProjectsPayload,
  ContextRole,
  CreateProjectInput,
  CreateProjectResponse,
  IssueCard,
  MilestoneRow,
  Project,
  ProjectContext,
  ProjectFinancialsSummary,
  ProjectLifecycle,
  ProjectReviewWorkflowResponse,
  ProjectTimeline,
  SaveProjectReviewWorkflowInput,
  UpdateProjectInput,
  UpdateProjectResponse,
  WorkflowPreview,
  WorkflowsPayload,
} from "../types";

export const projects = () => get<{ projects: Project[] }>("/api/projects");
export const createProject = (req: CreateProjectInput) =>
  post<CreateProjectResponse>("/api/projects", req);
export const updateProject = (project: string, req: UpdateProjectInput) =>
  patch<UpdateProjectResponse>(`/api/projects/${encodeURIComponent(project)}`, req);
export const archivedProjects = () => get<ArchivedProjectsPayload>("/api/projects?archived=1");
export const archivedProjectIssues = (project: string) =>
  get<{ issues: IssueCard[] }>(`/api/issues?project=${encodeURIComponent(project)}&archived=1`);
export const projectLifecycle = (project: string) =>
  get<ProjectLifecycle>(`/api/projects/${encodeURIComponent(project)}/lifecycle`);
export const archiveProject = (project: string, req: { confirmation: string; expected_revision: number }) =>
  post<ProjectLifecycle>(`/api/projects/${encodeURIComponent(project)}/archive`, req);
export const restoreProject = (project: string, req: { confirmation: string; expected_revision: number }) =>
  post<ProjectLifecycle>(`/api/projects/${encodeURIComponent(project)}/restore`, req);
export const upsertMilestone = (
  project: string,
  req: {
    id: string;
    title: string;
    exit?: string;
    description?: string;
    owner?: string;
    start_date?: string;
    target_date?: string;
    status?: "planned" | "active" | "achieved" | "cancelled";
  },
) => post<unknown>(`/api/projects/${encodeURIComponent(project)}/milestones`, req);
export const projectFinancials = (project: string) =>
  get<ProjectFinancialsSummary>(`/api/projects/${encodeURIComponent(project)}/financials`);
export const upsertBudgetLine = (
  project: string,
  req: { code: string; category: string; budget_minor: number; vendor_name?: string; currency?: string },
) => post<unknown>(`/api/projects/${encodeURIComponent(project)}/financials/budget`, req);
export const proposeVariation = (
  project: string,
  req: { title: string; cost_code: string; revenue_delta_minor?: number; cost_delta_minor?: number; task_id?: string },
) => post<unknown>(`/api/projects/${encodeURIComponent(project)}/financials/variations`, req);
export const approveVariation = (project: string, itemId: string, source = "board") =>
  post<unknown>(
    `/api/projects/${encodeURIComponent(project)}/financials/variations/${encodeURIComponent(itemId)}/approve`,
    { source },
  );
export const draftQuotation = (
  project: string,
  req: {
    direction: "client_quote" | "vendor_quote";
    title: string;
    amount_minor: number;
    vendor_name?: string;
    trade?: string;
    cost_code?: string;
    template_name?: string;
    note?: string;
    task_id?: string;
  },
) => post<unknown>(`/api/projects/${encodeURIComponent(project)}/financials/quotations`, req);
export const awardVendorQuote = (project: string, itemId: string) =>
  post<unknown>(
    `/api/projects/${encodeURIComponent(project)}/financials/quotations/${encodeURIComponent(itemId)}/award`,
    {},
  );
export const advanceClientQuote = (project: string, itemId: string) =>
  post<unknown>(
    `/api/projects/${encodeURIComponent(project)}/financials/quotations/${encodeURIComponent(itemId)}/advance`,
    {},
  );
export const submitBill = (
  project: string,
  req: {
    title: string;
    amount_minor: number;
    direction?: "vendor_bill" | "client_invoice";
    vendor_name?: string;
    cost_code?: string;
    milestone_id?: string;
    due_date?: string;
    po_match?: boolean;
    verified_match?: boolean;
    flag_note?: string;
    task_id?: string;
  },
) => post<unknown>(`/api/projects/${encodeURIComponent(project)}/financials/invoices`, req);
export const draftClientInvoice = (project: string, itemId: string) =>
  post<unknown>(
    `/api/projects/${encodeURIComponent(project)}/financials/invoices/${encodeURIComponent(itemId)}/draft`,
    {},
  );
export const approveVendorBill = (project: string, itemId: string) =>
  post<unknown>(
    `/api/projects/${encodeURIComponent(project)}/financials/bills/${encodeURIComponent(itemId)}/approve`,
    {},
  );
export const uploadProjectFinancialFile = (
  project: string,
  kind: "quotations" | "bills" | "invoices" | "variations",
  itemId: string,
  file: File,
) =>
  usingPrivateOperation(undefined, async (op) => {
    const form = new FormData();
    form.append("file", file, file.name);
    const resp = await privateFetch(
      `/api/projects/${encodeURIComponent(project)}/financials/${kind}/${encodeURIComponent(itemId)}/file`,
      {
        method: "POST",
        headers: {
          "X-Cadence-Board": "1",
          ...sessionHeaders(),
        },
        body: form,
      },
      op,
    );
    const parsed = await resp.json().catch(() => null);
    op.assertCurrent();
    return unwrapPostJson<{ ok: true; id: string; wiki_path: string }>(
      resp.status,
      `${resp.status} ${resp.statusText}`,
      parsed,
    );
  });
export const assignVendor = (
  project: string,
  req: { name: string; trade?: string; contact_name?: string; payment_terms?: string; accounting_contact_ref?: string },
) => post<unknown>(`/api/projects/${encodeURIComponent(project)}/financials/vendors`, req);
export const createShareLink = (
  project: string,
  req: { task_id: string; kind: "client_signoff" | "vendor_upload"; version?: number },
) =>
  post<{ id: string; url: string; token: string; task_id: string; kind: string; version: number }>(
    `/api/projects/${encodeURIComponent(project)}/share-links`,
    req,
  );
export const revokeShareLink = (project: string, itemId: string) =>
  post<unknown>(
    `/api/projects/${encodeURIComponent(project)}/share-links/${encodeURIComponent(itemId)}/revoke`,
    {},
  );
/** `GET /api/projects/<key>/policy` — the board's own policy record. The
 *  native and hosted shapes differ (CAD-2255), so this is handed back
 *  untyped and `features/projects/policyContract` validates it. */
export const projectPolicy = (project: string) =>
  get<unknown>(`/api/projects/${encodeURIComponent(project)}/policy`);
/** `POST /api/projects/<key>/policy` (CAD-1950, native) — the same writer
 *  the CLI calls. `members` is the full grant list. */
export const setProjectPolicyNative = (
  project: string,
  req: { visibility: "workspace-visible" | "private"; members: string[] },
) =>
  post<unknown>(`/api/projects/${encodeURIComponent(project)}/policy`, req);
/** `PUT /api/projects/<key>/policy` (AOS-530, hosted) — `grants` are
 *  verified member subject ids, `agent_grants` are verified `ap_<uuid>`
 *  agent profile ids, and `if_rev` pins the stored revision
 *  (`""` for a project with no row yet). */
export const setProjectPolicyHosted = (
  project: string,
  req: {
    visibility: "workspace-visible" | "private";
    grants: string[];
    members?: Array<{ userId: string; role: "owner" | "member" | "viewer" }>;
    agent_grants?: string[];
    if_rev: string;
  },
) =>
  put<unknown>(`/api/projects/${encodeURIComponent(project)}/policy`, req);
export const projectReviewWorkflow = (project: string) =>
  get<ProjectReviewWorkflowResponse>(
    `/api/projects/${encodeURIComponent(project)}/review-workflow`,
  );
export const saveProjectReviewWorkflow = (project: string, req: SaveProjectReviewWorkflowInput) =>
  put<ProjectReviewWorkflowResponse>(
    `/api/projects/${encodeURIComponent(project)}/review-workflow`,
    req,
  );
export const projectContext = (project: string, role: ContextRole = "pm", expectedRevision?: string) => {
  const query = new URLSearchParams({ role });
  if (expectedRevision) query.set("expected_revision", expectedRevision);
  return get<ProjectContext>(
    `/api/projects/${encodeURIComponent(project)}/context?${query.toString()}`,
  );
};
/** `GET /api/projects/<key>/workflows` — the project's stored workflows (CAD-496). */
export const workflows = (project: string) =>
  get<WorkflowsPayload>(`/api/projects/${encodeURIComponent(project)}/workflows`);
/**
 * `GET /api/projects/<key>/workflows/<name>/preview?inputs=<json>` —
 * what `plan propose --workflow` renders for these inputs. The query
 * is built by hand (encodeURIComponent, not URLSearchParams) because
 * the server decodes %XX but does not treat '+' as a space.
 */
export const workflowPreview = (project: string, name: string, inputs: Record<string, string>) =>
  get<WorkflowPreview>(
    `/api/projects/${encodeURIComponent(project)}/workflows/${encodeURIComponent(name)}/preview` +
      `?inputs=${encodeURIComponent(JSON.stringify(inputs))}`,
  );
/**
 * `POST /api/projects/<key>/workflows/<name>/propose` — relays the
 * daemon's `plan_propose` (the same call `cadence plan propose
 * --workflow` makes); operator-only on the board.
 */
export const workflowPropose = (project: string, name: string, inputs: Record<string, string>) =>
  post<Record<string, unknown>>(
    `/api/projects/${encodeURIComponent(project)}/workflows/${encodeURIComponent(name)}/propose`,
    { inputs },
  );
/** `GET /api/milestones?project=` — progress and worst health per milestone. */
export const milestones = (project: string) =>
  get<{ milestones: MilestoneRow[] }>(`/api/milestones?project=${encodeURIComponent(project)}`);
/** CAD-2240: `GET /api/projects/<key>/timeline` — hosted boards only; any other board answers 501. */
export const projectTimeline = (project: string, query: { before?: string | null; kinds?: string[]; open?: boolean; limit?: number }, signal?: AbortSignal) => {
  const params = new URLSearchParams();
  if (query.limit) params.set("limit", String(query.limit));
  if (query.before) params.set("before", query.before);
  if (query.kinds?.length) params.set("kind", query.kinds.join(","));
  if (query.open) params.set("open", "1");
  const qs = params.toString();
  return get<ProjectTimeline>(`/api/projects/${encodeURIComponent(project)}/timeline${qs ? `?${qs}` : ""}`, signal);
};
