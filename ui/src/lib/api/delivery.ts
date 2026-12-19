import type {
  LanePayload,
  LaneSnapshotDiffPayload,
  LaneSnapshotsPayload,
  LaneSnapshotUndoPayload,
} from "../../features/issues/lane";
import { get, post, type WriteResp } from "./http";
import type {
  ApprovalRequestState,
  ApproveCardView,
  HostedApprovalRequest,
  HostedMergeReceipt,
  HostedReviewReceipt,
  HostedSendBackReceipt,
  HostedStepUpChallenge,
  HostedStepUpVerified,
} from "./types";
import type {
  HostedLocalCancelRequest,
  HostedLocalDaemonsResponse,
  HostedLocalDispatchRequest,
  HostedLocalDispatchResponse,
  HostedLocalRetryRequest,
  UpdateBanner,
  UpdateCheck,
  UpdateStatus,
} from "../types";

export const submitDeliverable = (id: string, req: { summary: string; artifact?: string }) =>
  post<WriteResp>(`/api/issues/${encodeURIComponent(id)}/deliverable/submit`, req);
export const decideDeliverable = (
  id: string,
  req: { decision: "approved" | "changes_requested"; version: number; source: string; note?: string },
) => post<WriteResp>(`/api/issues/${encodeURIComponent(id)}/deliverable/decide`, req);
/** `POST /api/epics/<id>/stage` — relays `epic_stage`; operator-only on the board. */
export const moveStage = (epic: string, stage: string, note?: string) =>
  post<{ epic: string; from: string; to: string; by: string; at: string }>(
    `/api/epics/${encodeURIComponent(epic)}/stage`,
    note && note.trim() ? { stage, note: note.trim() } : { stage },
  );
/** `POST /api/delivery/<id>/merge` — the operator's merge approval
 *  (CAD-431, CAD-140): the daemon records the approval object and
 *  lands pinned to the reviewed head. `sha` is REQUIRED — the head
 *  the card showed; a moved head refuses with 409 `head_moved` and
 *  nothing is recorded. */
export const mergeDelivery = (issue: string, sha: string) =>
  post<Record<string, unknown>>(
    `/api/delivery/${encodeURIComponent(issue)}/merge`,
    sha ? { sha } : {},
  );
/** `POST /api/delivery/<id>/decline` — the operator declines with a
 *  reason (CAD-140); the worker loop stands down. */
export const declineDelivery = (issue: string, reason: string) =>
  post<Record<string, unknown>>(`/api/delivery/${encodeURIComponent(issue)}/decline`, { reason });
/** Hosted tenant board's `GET /api/approvals/gate` (`CAD-1946`) — server-side merge gate card state. */
export const approvalGate = (
  repo: string,
  pr: number,
  context?: { issue?: string; project?: string; head?: string; fresh?: boolean },
  signal?: AbortSignal,
) =>
  get<ApproveCardView>(
    `/api/approvals/gate?repo=${encodeURIComponent(repo)}&pr=${pr}${context?.project ? `&project=${encodeURIComponent(context.project)}` : ""}${context?.issue ? `&issue=${encodeURIComponent(context.issue)}` : ""}${context?.head ? `&head=${encodeURIComponent(context.head)}` : ""}${context?.fresh ? "&fresh=1" : ""}`,
    signal,
  );
/** Hosted tenant board's `GET /api/approvals/requests` (`AOS-919`) — list staged `apr_*` approval requests. */
export const approvalRequests = (
  params?: { project?: string; issue?: string; state?: ApprovalRequestState },
  signal?: AbortSignal,
) => {
  const query = new URLSearchParams();
  if (params?.project) query.set("project", params.project);
  if (params?.issue) query.set("issue", params.issue);
  if (params?.state) query.set("state", params.state);
  const qs = query.toString();
  return get<{ ok: true; requests: HostedApprovalRequest[] }>(
    `/api/approvals/requests${qs ? `?${qs}` : ""}`,
    signal,
  );
};
/** Hosted tenant board's `GET /api/approvals/requests/:id` (`AOS-919`) — fetch one `apr_*` or `APR-*` request. */
export const approvalRequest = (id: string, signal?: AbortSignal) =>
  get<{ ok: true; request: HostedApprovalRequest }>(
    `/api/approvals/requests/${encodeURIComponent(id)}`,
    signal,
  );
/** Hosted tenant board's `POST /api/approvals/requests/:id/reject` (`AOS-919`) — owner-only rejection of a pending request. */
export const rejectApprovalRequest = (id: string, reason?: string) =>
  post<{ ok: true; request: HostedApprovalRequest }>(
    `/api/approvals/requests/${encodeURIComponent(id)}/reject`,
    reason && reason.trim() ? { reason: reason.trim() } : {},
  );
export const startManagedReviews = (body: { project: string; issue: string; repo: string; pr: number; head: string }) =>
  post<HostedReviewReceipt>("/api/approvals/reviews", body);
/** Hosted tenant board's `POST /api/approvals/merge` (`CAD-1946`) — record approval + enqueue atomically (requires fresh OTP step-up). */
export const approveAndMerge = (body: {
  repo: string;
  pr: number;
  head: string;
  issue?: string;
  project?: string;
  request_id?: string;
  intent?: "queue" | "approve_and_queue";
}) => post<HostedMergeReceipt>("/api/approvals/merge", body);
/** Hosted tenant board's `POST /api/approvals/send-back` (`CAD-1946`) — send ticket back and dequeue PR if queued. */
export const sendBackApproval = (body: {
  project: string;
  issue: string;
  reason: string;
  repo?: string;
  pr?: number;
}) => post<HostedSendBackReceipt>("/api/approvals/send-back", body);
/** Hosted tenant board's `POST /api/approvals/step-up/send` (`CAD-1946`) — start a 6-digit email OTP step-up challenge. */
export const sendApprovalStepUp = () => post<HostedStepUpChallenge>("/api/approvals/step-up/send", {});
/** Hosted tenant board's `POST /api/approvals/step-up/verify` (`CAD-1946`) — complete 6-digit email OTP step-up for 15 minutes. */
export const verifyApprovalStepUp = (challenge_id: string, code: string) =>
  post<HostedStepUpVerified>("/api/approvals/step-up/verify", { challenge_id, code });
/** `POST /api/approvals/approve` (CAD-1218) — records the operator's
 *  merge approval for the exact head the drawer showed. A moved head
 *  refuses with 409 `head_moved`; a head with an earlier record refuses. */
export const approveHead = (repo: string, pr: number, head: string, context?: { issue?: string; project?: string }) =>
  post<{ approval_id: string }>("/api/approvals/approve", {
    repo,
    pr,
    head,
    ...(context?.issue ? { issue: context.issue } : {}),
    ...(context?.project ? { project: context.project } : {}),
  });
/** `GET /api/approvals/state` (CAD-1218) — whether this head has an
 *  approval in force, revoked, or none. */
export const approvalState = (repo: string, pr: number, head: string, context?: { issue?: string; project?: string }) =>
  get<{
    state: "in-force" | "revoked" | "missing";
    approval_id?: string;
    board_revocable?: boolean;
    verdicts?: unknown[];
    precheck?: { verdicts?: unknown[] };
  }>(
    `/api/approvals/state?repo=${encodeURIComponent(repo)}&pr=${pr}&head=${encodeURIComponent(head)}${context?.issue ? `&issue=${encodeURIComponent(context.issue)}` : ""}${context?.project ? `&project=${encodeURIComponent(context.project)}` : ""}`,
  );
/** `POST /api/approvals/<id>/revoke` (CAD-1218) — withdraw that approval. */
export const revokeApproval = (id: string, reason: string) =>
  post<Record<string, unknown>>(`/api/approvals/${encodeURIComponent(id)}/revoke`, { reason });
/** CAD-561: the Settings Update card — current version, the last
 *  check, the running update's progress and the drain state. */
export const updateStatus = () => get<UpdateStatus>("/api/update");
/** The draining banner, cheap enough for every page to poll. */
export const updateBanner = () => get<UpdateBanner | null>("/api/update/banner");
/** Run the real check (gh) now — the operator's Check for updates. */
export const updateCheck = () => post<UpdateCheck>("/api/update/check", {});
/** Start the update: the same pipeline as `cadence update`. */
export const startUpdate = () => post<{ started: boolean }>("/api/update", {});
/** `GET /api/issues/<id>/lane` — the card's live agent, or `lane: null`. */
export const lane = (id: string) => get<LanePayload>(`/api/issues/${encodeURIComponent(id)}/lane`);
/** Ask for status. Optional extra is appended to the `status?` template server-side. */
export const laneAsk = (id: string, text?: string) =>
  post<Record<string, unknown>>(
    `/api/issues/${encodeURIComponent(id)}/lane/ask`,
    text ? { text } : {},
  );
/** A real operator instruction on the lane thread. */
export const laneInstruct = (id: string, text: string) =>
  post<Record<string, unknown>>(`/api/issues/${encodeURIComponent(id)}/lane/instruct`, { text });
export const laneInterrupt = (id: string) =>
  post<Record<string, unknown>>(`/api/issues/${encodeURIComponent(id)}/lane/interrupt`, {});
export const laneStop = (id: string) =>
  post<Record<string, unknown>>(`/api/issues/${encodeURIComponent(id)}/lane/stop`, {});
export const laneUnfence = (id: string, body: { status: string; note?: string; resume?: boolean }) =>
  post<Record<string, unknown>>(`/api/issues/${encodeURIComponent(id)}/lane/unfence`, body);
export const laneReassign = (id: string, body: { provider: string; model?: string; effort?: string; note?: string }) =>
  post<Record<string, unknown>>(`/api/issues/${encodeURIComponent(id)}/lane/reassign`, body);
export const laneSnapshots = (id: string) =>
  get<LaneSnapshotsPayload>(`/api/issues/${encodeURIComponent(id)}/lane/snapshots`);
export const laneSnapshotDiff = (id: string, from: string, to?: string) => {
  const qs = new URLSearchParams({ from });
  if (to) qs.set("to", to);
  return get<LaneSnapshotDiffPayload>(`/api/issues/${encodeURIComponent(id)}/lane/snapshots/diff?${qs.toString()}`);
};
export const laneSnapshotUndo = (id: string, to: string, force = false) =>
  post<LaneSnapshotUndoPayload>(`/api/issues/${encodeURIComponent(id)}/lane/snapshot-undo`, {
    to,
    force,
  });
/** CAD-2746: owner-only connected local daemons directory. */
export const localDaemons = (signal?: AbortSignal) => get<HostedLocalDaemonsResponse>("/api/local-agents", signal);
/** CAD-2746: owner-only hosted issue -> connected daemon dispatch. */
export const localDispatch = (id: string, body: HostedLocalDispatchRequest) =>
  post<HostedLocalDispatchResponse>(`/api/issues/${encodeURIComponent(id)}/local-dispatch`, body);
/** CAD-2777: owner-only cancel of an active hosted local assignment. */
export const localDispatchCancel = (id: string, body: HostedLocalCancelRequest) =>
  post<HostedLocalDispatchResponse>(`/api/issues/${encodeURIComponent(id)}/local-dispatch/cancel`, body);
/** CAD-2777: owner-only retry of a blocked hosted local assignment. */
export const localDispatchRetry = (id: string, body: HostedLocalRetryRequest) =>
  post<HostedLocalDispatchResponse>(`/api/issues/${encodeURIComponent(id)}/local-dispatch/retry`, body);
