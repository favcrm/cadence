import { ApiError, type HostedApprovalRequest } from "../../lib/api";
import type { IssueDetail } from "../../lib/types";
import { prRef } from "./model";

export const IMAGE_ARTIFACT_RE = /\.(?:png|jpe?g|webp|gif|svg)$/i;
export const MAX_INLINE_FILES = 8;

export function resolvePrSpec(
  detail: IssueDetail,
  request: HostedApprovalRequest | null,
  approvalId?: string | null,
): string | null {
  if (request) return `${request.repo}#${request.pr}`;
  if (detail.pending_approval) return `${detail.pending_approval.repo}#${detail.pending_approval.pr}`;
  if (approvalId) return prRef(detail.refs)?.href ?? null;
  return null;
}

export function hasActiveApprovalWorkbench(detail: IssueDetail, approvalId?: string | null): boolean {
  return Boolean((approvalId && approvalId.trim()) || detail.pending_approval || detail.deliverable);
}

export function workbenchRendersDeliverable(
  detail: IssueDetail,
  approvalId: string | null | undefined,
  hosted: boolean,
): boolean {
  if (!detail.deliverable) return false;
  if (hosted && (approvalId || detail.pending_approval)) return false;
  return true;
}

export type TranslateFn = (key: string) => string;

export function formatReviewKind(kind: string | null | undefined, t: TranslateFn): string {
  const norm = (kind ?? "").trim().toLowerCase();
  if (!norm) return t("Review");
  if (norm === "standards" || norm === "pr-standards") return t("Standards review");
  if (norm === "spec-security" || norm === "spec" || norm === "security") return t("Spec & Security review");
  if (norm === "browser-qa" || norm === "qa") return t("Browser QA");
  return norm.replace(/[-_]+/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());
}

export function formatDeliveryPolicy(deliveryClass: string | null | undefined, t: TranslateFn): string {
  const norm = (deliveryClass ?? "").trim().toLowerCase();
  if (!norm) return "—";
  if (norm === "strict") return t("Protected review");
  if (norm === "consequential") return t("Standard review");
  if (norm === "routine") return t("Routine");
  return deliveryClass ?? "—";
}

function normalizeTitleComparison(text: string): string {
  return text
    .toLowerCase()
    .replace(/^[a-z]+-\d+\s*[:·-]\s*/i, "")
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

export function dedupTitle(candidate: string | null | undefined, issueTitle: string): string | null {
  const trimmed = candidate?.trim();
  if (!trimmed) return null;
  const a = normalizeTitleComparison(trimmed);
  const b = normalizeTitleComparison(issueTitle);
  if (!a) return null;
  if (a === b || (b.length >= 16 && (a.includes(b) || b.includes(a)))) return null;
  return trimmed;
}

export function plainMarkdownExcerpt(md: string | null | undefined, maxLen = 120): string {
  if (!md) return "";
  const lines = md
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => {
      if (!line) return false;
      return !/^#{1,6}\s+(?:verdict\b|spec\/security review\b|summary\b|concrete blockers\b|evidence\b|acceptance[- ]criterion verification\b)/i.test(line);
    })
    .map((line) => line.replace(/^#{1,6}\s+/, "").replace(/^[-*+]\s+/, ""));
  const joined = lines
    .join(" ")
    .replace(/[`*_~]/g, "")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
  if (!joined) return "";
  if (joined.length <= maxLen) return joined;
  const cut = joined.slice(0, maxLen);
  const lastSpace = cut.lastIndexOf(" ");
  const trimmed = (lastSpace > maxLen * 0.5 ? cut.slice(0, lastSpace) : cut).replace(/[.,;:!?…]+$/, "").trim();
  return `${trimmed}…`;
}

export function formatDeliverableStatus(status: string, t: TranslateFn): string {
  if (status === "approved") return t("Approved");
  if (status === "changes_requested") return t("Changes requested");
  return t("Pending review");
}

export function formatEpochSeconds(seconds: number | null | undefined): string | null {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds <= 0) return null;
  const d = new Date(seconds * 1000);
  if (Number.isNaN(d.getTime())) return null;
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function approvalErrorMessage(err: unknown, t: TranslateFn): string {
  if (err instanceof ApiError) {
    if (err.status === 404) return t("Approval request was not found or has expired.");
    if (err.status === 501) return t("Approval requests are not supported on this board yet.");
    if (err.status === 401 || err.status === 403) return err.message || t("You do not have access to inspect this approval request.");
    return err.message;
  }
  return t("Could not load approval request details.");
}
