import {
  approvable,
  isExternalToolDecision,
  isLegacyExternalRequest,
  knowledgeConflictChange,
  stagedDomain,
  stagedDomainLabel,
  visible,
  type StagedWrite,
} from "./stagedWrite";
import type { DecisionsState } from "./useDecisions";

export interface BulkEligibility {
  eligible: boolean;
  reason?: string;
}

export interface BatchPartitionItem {
  id: string;
  index: number;
  write: StagedWrite | null;
}

export interface BatchGuardItem extends BatchPartitionItem {
  reason: string;
}

/**
 * Fail-closed check deciding whether a staged write can be pre-selected
 * and applied inside a multi-item Overview batch.
 */
export function bulkEligibility(write: StagedWrite, receiptsSupported: boolean): BulkEligibility {
  if (write.status !== "pending") {
    return { eligible: false, reason: "Already decided" };
  }
  if (!approvable(write)) {
    return { eligible: false, reason: "Missing verifiable request details" };
  }
  if (write.kind === "action_batch") {
    return { eligible: false, reason: "Action batch — review sample individually" };
  }
  if (write.kind === "share_request") {
    return { eligible: false, reason: "Workspace share — review recipients" };
  }
  if (write.kind === "access_request") {
    return { eligible: false, reason: "Access request — verify permission scope" };
  }
  if (write.kind === "reminder_propose") {
    return { eligible: false, reason: "Reminder schedule — confirm wording & timing" };
  }
  if (write.kind === "agent_profile_propose_create") {
    return { eligible: false, reason: "New agent role — inspect capabilities" };
  }
  if (isExternalToolDecision(write) || isLegacyExternalRequest(write, receiptsSupported)) {
    return { eligible: false, reason: "External delivery — verify recipient & content" };
  }
  if (knowledgeConflictChange(write) !== null) {
    return { eligible: false, reason: "Knowledge conflict — compare existing note" };
  }
  if (!write.changesComplete) {
    return { eligible: false, reason: "Incomplete change summary" };
  }
  if (write.changes.some((change) => change.kind === "removed")) {
    return { eligible: false, reason: "Removes existing fields — verify loss" };
  }
  return { eligible: true };
}

export function partitionGroupQueue(
  queue: readonly string[],
  decisions: DecisionsState,
): { ready: BatchPartitionItem[]; guarded: BatchGuardItem[] } {
  const ready: BatchPartitionItem[] = [];
  const guarded: BatchGuardItem[] = [];
  for (let index = 0; index < queue.length; index += 1) {
    const id = queue[index]!;
    const write = decisions.rows.find((row) => row.id === id) ?? null;
    if (!write) {
      guarded.push({ id, index, write: null, reason: "Request unavailable or already settled" });
      continue;
    }
    const verdict = bulkEligibility(write, decisions.externalApprovalReceipts);
    if (verdict.eligible) {
      ready.push({ id, index, write });
    } else {
      guarded.push({ id, index, write, reason: verdict.reason ?? "Requires individual review" });
    }
  }
  return { ready, guarded };
}

/** Human-readable one-line summary of what a staged write will change. */
export function summarizeWriteDelta(write: StagedWrite, t: (english: string) => string): string {
  const place = [write.app, write.target?.label].filter((part): part is string => !!part).join(" · ");
  const first = write.changes[0];
  if (first) {
    const label = visible(first.label);
    const preview =
      first.kind === "changed" && first.after != null
        ? `${label} → ${visible(first.after)}`
        : first.kind === "added" && first.after != null
          ? `+${label}: ${visible(first.after)}`
          : first.kind === "removed"
            ? `−${label}`
            : label;
    const more = write.changes.length > 1 ? ` (+${write.changes.length - 1})` : "";
    return place ? `${place} — ${preview}${more}` : `${preview}${more}`;
  }
  if (place) return place;
  return t(stagedDomainLabel(stagedDomain(write)));
}
