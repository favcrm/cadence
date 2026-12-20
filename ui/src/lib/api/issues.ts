import { ApiError, errorMessage } from "../apiError";
import { notifyPrivateSessionRequired, privateFetch, usingPrivateOperation, type PrivateOperation } from "../privateSession";
import { sessionHeaders } from "../sessionKey";
import type { IssueCard, IssueDetail, IssueHistoryEntry, MemoryCard, MemoryDetail, TicketSubTask } from "../types";
import { get, post, refusedUpload, write, type KickoffOptions, type WriteResp } from "./http";
import type { TenderReview, TenderReviewCommand } from "./types";

export const issues = (project?: string) =>
  get<{ issues: IssueCard[] }>(
    project ? `/api/issues?project=${encodeURIComponent(project)}` : "/api/issues",
  );

export const issue = (id: string) => get<IssueDetail>(`/api/issues/${id}`);

export const tenderReview = (id: string) => usingPrivateOperation(undefined, async (op) => {
  const response = await privateFetch(`/api/issues/${encodeURIComponent(id)}/tender-review`, {
    headers: sessionHeaders(),
    cache: "no-store",
  }, op);
  const body = await response.json().catch(() => null);
  op.assertCurrent();
  if (!response.ok) {
    notifyPrivateSessionRequired(response.status, body, op);
    throw new ApiError(errorMessage(body, `${response.status} ${response.statusText}`), response.status, {
      code: refusedUpload(body, response.status, response.statusText).code,
    });
  }
  return body as TenderReview;
});

export const updateTenderReview = (id: string, command: TenderReviewCommand) =>
  post<TenderReview>(`/api/issues/${encodeURIComponent(id)}/tender-review`, command);

export const tenderClientDrafts = (id: string, revision: number, operation?: PrivateOperation) =>
  usingPrivateOperation(operation, async (op) => {
    const response = await privateFetch(`/api/issues/${encodeURIComponent(id)}/tender-review/client-drafts?revision=${revision}`, {
      headers: sessionHeaders(),
      cache: "no-store",
    }, op);
    if (!response.ok) {
      const body = await response.json().catch(() => null);
      op.assertCurrent();
      notifyPrivateSessionRequired(response.status, body, op);
      throw new ApiError(errorMessage(body, `${response.status} ${response.statusText}`), response.status, {
        code: refusedUpload(body, response.status, response.statusText).code,
      });
    }
    const bytes = await response.arrayBuffer();
    op.assertCurrent();
    return bytes;
  });

export const history = (id: string, limit = 10) =>
  get<{ id: string; history: IssueHistoryEntry[] }>(
    `/api/issues/${id}/history?limit=${limit}`,
  );

export const file = async (id: string, operation?: PrivateOperation) => {
  return usingPrivateOperation(operation, async (op) => {
    const resp = await privateFetch(`/api/issues/${id}/file`, { headers: sessionHeaders() }, op);
    if (!resp.ok) throw new ApiError(`${resp.status} ${resp.statusText}`, resp.status);
    const text = await resp.text();
    op.assertCurrent();
    return text;
  });
};

export const memories = (opts: { project?: string; status?: string; type?: string } = {}) => {
  const q = new URLSearchParams();
  if (opts.project) q.set("project", opts.project);
  if (opts.status) q.set("status", opts.status);
  if (opts.type) q.set("type", opts.type);
  const s = q.toString();
  return get<{ memories: MemoryCard[]; memory_errors?: string[] }>(
    `/api/memories${s ? `?${s}` : ""}`,
  );
};

export const memory = (project: string, slug: string) =>
  get<MemoryDetail>(
    `/api/memories/${encodeURIComponent(project)}/${encodeURIComponent(slug)}`,
  );

export const create = (req: {
  project: string;
  title: string;
  priority?: string;
  owner?: string;
  component?: string;
  tags?: string[];
  parent?: string;
  blocked_by?: string[];
  /** CAD-140: the report/idea description, filed with the issue. */
  body?: string;
  start_date?: string;
  due_date?: string;
  work_type?: string;
  milestone?: string;
  checklist?: string[];
  /** CAD-2188: a retry with the same key answers the ticket the first call made. */
  idempotency_key?: string;
}) => write("POST", "/api/issues", req);

export const startProposal = (id: string, req: {
  project: string;
  title: string;
  body: string;
  agent: string;
  confirm_artifacts?: true;
}) => post<unknown>(`/api/issues/proposals/${encodeURIComponent(id)}/start`, req);

export const patch = (
  id: string,
  patch: {
    status?: string;
    priority?: string;
    owner?: string;
    component?: string;
    title?: string;
    body?: string;
    /** Replaces the tag list; `[]` clears it. */
    tags?: string[];
    start_date?: string;
    due_date?: string;
    work_type?: string;
    milestone?: string;
    custom_fields?: Record<string, string>;
    sub_tasks?: TicketSubTask[] | null;
  },
  ifRev?: string,
) => write("PATCH", `/api/issues/${id}`, { ...patch, if_rev: ifRev });

export const link = (id: string, type: string, target: string, ifRev?: string) =>
  write("POST", `/api/issues/${id}/links`, { type, target, if_rev: ifRev });

export const unlink = (id: string, type: string, target: string, ifRev?: string) =>
  write("DELETE", `/api/issues/${id}/links`, { type, target, if_rev: ifRev });

export const addRef = (
  id: string,
  kind: string,
  target: { url?: string; path?: string },
  label?: string,
  ifRev?: string,
) => write("POST", `/api/issues/${id}/refs`, { kind, ...target, label, if_rev: ifRev });

export const comment = (id: string, body: string, ifRev?: string) =>
  write("POST", `/api/issues/${id}/comments`, { body, if_rev: ifRev });

/** `GET /api/issues/<id>/kickoff` — providers, models, groups, defaults. */
export const kickoffOptions = (id: string) =>
  get<KickoffOptions>(`/api/issues/${encodeURIComponent(id)}/kickoff`);

/** `POST /api/issues/<id>/kickoff` — operator join + dispatch. */
export const kickoff = (
  id: string,
  body: {
    group: string;
    provider: string;
    model?: string;
    effort?: string;
    alias?: string;
    note?: string;
  },
) => write("POST", `/api/issues/${encodeURIComponent(id)}/kickoff`, body);

export const attach = async (id: string, name: string, data: Blob, operation?: PrivateOperation): Promise<WriteResp> => {
  return usingPrivateOperation(operation, async (op) => {
    const resp = await privateFetch(
      `/api/issues/${id}/artifacts?name=${encodeURIComponent(name)}`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/octet-stream",
          "X-Cadence-Board": "1",
          ...sessionHeaders(),
        },
        body: data,
      },
      op,
    );
    const parsed = await resp.json().catch(() => null);
    op.assertCurrent();
    if (!resp.ok) {
      throw new ApiError(
        errorMessage(parsed, `${resp.status} ${resp.statusText}`),
        resp.status,
        parsed ?? undefined,
      );
    }
    return parsed as WriteResp;
  });
};

export const artifactUrl = (id: string, name: string) =>
  `/api/issues/${id}/artifacts/${encodeURIComponent(name)}`;

/** A plan decision's request: approve takes nothing, reject a reason. */
export function planDecision(
  epic: string,
  verb: "approve" | "reject",
  reason?: string,
): { path: string; body: { reason?: string } } {
  const path = `/api/plans/${encodeURIComponent(epic)}/${verb}`;
  if (verb === "approve") return { path, body: {} };
  const why = (reason ?? "").trim();
  if (!why) throw new ApiError("a rejection needs a reason", 400, { code: "reason_required" });
  return { path, body: { reason: why } };
}

/** `POST /api/plans/<epic>/approve|reject` — operator-only (CAD-328). */
export const decidePlan = (epic: string, verb: "approve" | "reject", reason?: string) => {
  let req: ReturnType<typeof planDecision>;
  try {
    req = planDecision(epic, verb, reason);
  } catch (e) {
    return Promise.reject(e);
  }
  return post<Record<string, unknown>>(req.path, req.body);
};

/** `POST /api/issues/<id>/answers` — the operator's answer report. */
export const answer = (issue: string, question: string, text: string) =>
  write("POST", `/api/issues/${encodeURIComponent(issue)}/answers`, { question, text });

/**
 * `POST /api/reports` (CAD-140) — file a question, feedback, idea
 * or bug through the canonical intake path. `project` is the board
 * filed from: ideas land there, every other kind routes to the
 * `cadence` project server-side. Answers a `WriteResp`.
 */
export const report = (req: {
  kind: "question" | "feedback" | "idea" | "bug";
  project: string;
  title: string;
  priority?: string;
  body?: string;
}) => write("POST", "/api/reports", req);

/**
 * `POST /api/ideas/<id>/decide` (CAD-140) — the operator's idea
 * decision: `approve` takes nothing, `reject` needs a reason, `park`
 * needs a `park_until` date. `expect_rev` binds the call to the
 * issue shown — a moved issue refuses with 409 `stale_view`.
 * Attribution is the board's proven connection, never a body field.
 */
export const ideaDecide = (
  issue: string,
  action: "approve" | "reject" | "park",
  opts: { reason?: string; park_until?: string; expect_rev: string },
) =>
  post<Record<string, unknown>>(
    `/api/ideas/${encodeURIComponent(issue)}/decide`,
    {
      action,
      ...(opts?.reason ? { reason: opts.reason } : {}),
      ...(opts?.park_until ? { park_until: opts.park_until } : {}),
      ...(opts?.expect_rev ? { expect_rev: opts.expect_rev } : {}),
    },
  );
