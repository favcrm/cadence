import { ApiError } from "./apiError";
import { api, type ApproveCardState, type ApproveCardView, type HostedApprovalRequest } from "./api";
import { onPrivateSessionReset } from "./privateSession";

const APPROVE_CARD_STATES = new Set<ApproveCardState>([
  "ready",
  "needs_1",
  "needs_n",
  "merging",
  "merged",
  "head_moved",
  "ejected",
  "unavailable",
]);

export const GATE_ROLE_RESTRICTED_CODES = new Set([
  "member_role",
  "owner_required",
  "approver_not_allowed",
]);

export const GATE_UNSUPPORTED_404_CODES = new Set([
  "",
  "not_implemented",
  "unknown_route",
  "route_not_found",
]);

export type HostedGateResourceResult =
  | { kind: "card"; card: ApproveCardView }
  | { kind: "unsupported" }
  | { kind: "member_restricted" };

export interface ApprovalGateTarget {
  repo: string;
  pr: number;
  issue?: string;
  project?: string;
  head?: string;
}

const lastErrors = new Map<string, unknown>();
const lastRequestErrors = new Map<string, unknown>();
onPrivateSessionReset(() => {
  lastErrors.clear();
  lastRequestErrors.clear();
});

export function lastApprovalRequestError(id: string): unknown {
  return lastRequestErrors.get(id);
}

export async function fetchApprovalRequestResult(id: string): Promise<HostedApprovalRequest> {
  try {
    const res = await api.approvalRequest(id);
    lastRequestErrors.delete(id);
    return res.request;
  } catch (err) {
    lastRequestErrors.set(id, err);
    throw err;
  }
}

export function approvalGateKey(target: ApprovalGateTarget): string {
  return JSON.stringify([
    target.repo.toLowerCase(),
    target.pr,
    target.project && target.project !== "all" ? target.project : null,
    target.issue || null,
    target.head && target.head.trim() ? target.head.trim() : null,
  ]);
}

export function parseApprovalGateKey(key: string): ApprovalGateTarget {
  const [repo, pr, project, issue, head] = JSON.parse(key) as [
    string,
    number,
    string | null,
    string | null,
    string | null,
  ];
  return {
    repo,
    pr,
    ...(project ? { project } : {}),
    ...(issue ? { issue } : {}),
    ...(head ? { head } : {}),
  };
}

export function lastApprovalGateError(key: string): unknown {
  return lastErrors.get(key);
}

export function isApproveCardView(value: unknown): value is ApproveCardView {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<ApproveCardView>;
  return (
    candidate.ok === true &&
    typeof candidate.state === "string" &&
    APPROVE_CARD_STATES.has(candidate.state as ApproveCardState) &&
    Array.isArray(candidate.checklist) &&
    candidate.details !== undefined &&
    candidate.details !== null &&
    typeof candidate.details.head_sha === "string" &&
    Array.isArray(candidate.details.reasons)
  );
}

export async function fetchHostedGateResult(
  target: ApprovalGateTarget,
  opts?: { fresh?: boolean },
): Promise<HostedGateResourceResult> {
  const key = approvalGateKey(target);
  try {
    const data = await api.approvalGate(target.repo, target.pr, {
      issue: target.issue,
      project: target.project,
      head: target.head,
      ...(opts?.fresh ? { fresh: true } : {}),
    });
    lastErrors.delete(key);
    if (!isApproveCardView(data)) {
      return { kind: "unsupported" };
    }
    return { kind: "card", card: data };
  } catch (err) {
    if (err instanceof ApiError) {
      const codes = [err.check, err.code].filter((value): value is string => Boolean(value && value.trim()));
      const isUnsupported =
        err.status === 501 ||
        (err.status === 404 &&
          !(err.check ?? "").trim() &&
          GATE_UNSUPPORTED_404_CODES.has((err.code ?? "").trim()));
      if (isUnsupported) {
        lastErrors.delete(key);
        return { kind: "unsupported" };
      }
      if (err.status === 403 && codes.some((code) => GATE_ROLE_RESTRICTED_CODES.has(code))) {
        lastErrors.delete(key);
        return { kind: "member_restricted" };
      }
    }
    lastErrors.set(key, err);
    throw err;
  }
}
