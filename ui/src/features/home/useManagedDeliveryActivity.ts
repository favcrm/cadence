import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { api, type HostedManagedReview } from "../../lib/api";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed } from "../../lib/privateSession";
import type { ManagedDeliveryTarget } from "../../lib/types";
import { prTarget } from "./ApproveHead";
import { isApproveCardView } from "./HostedMergeGate";
import type { RailTone } from "./railModel";

const POLL_MS = 45_000;
const READS_PER_POLL = 3;
const announced = new Set<string>();
onPrivateSessionReset(() => announced.clear());

export const deliveryTargetKey = ({ project, issue, repo, pr }: ManagedDeliveryTarget) =>
  `${project}\t${issue}\t${repo}\t${pr}`;

type DeliverySnapshot = { head: string; review: HostedManagedReview; wasEjected: boolean };
const NO_DELIVERY_TARGETS: readonly ManagedDeliveryTarget[] = [];

type DeliveryCard = {
  kind: "managed_delivery";
  key: string;
  target: ManagedDeliveryTarget;
  head: string | null;
  placement: "approval" | "attention" | "recent";
  label: string;
  tone: RailTone;
  live?: boolean;
  summary?: string;
  at: number;
};

function deliveryCardStatus(
  phase: string,
  allPassed: boolean,
  wasEjected: boolean,
): Pick<DeliveryCard, "placement" | "label" | "tone" | "live" | "summary"> {
  switch (phase) {
    case "ready_for_approval": return { placement: "approval", label: "Ready for approval", tone: "warn" };
    case "ready_to_queue": return { placement: "attention", label: "Ready to queue", tone: "info", summary: "Already approved" };
    case "not_started": return { placement: "attention", label: "Start managed reviews", tone: "info" };
    case "changes_requested": return { placement: "attention", label: "Review needs attention", tone: "warn" };
    case "reviewing": return { placement: "recent", label: "Reviews in progress", tone: "info", live: true };
    case "waiting_for_gate":
      if (wasEjected) return { placement: "attention", label: "Removed from merge queue", tone: "warn" };
      return allPassed
        ? { placement: "recent", label: "Reviews finished", tone: "ok", summary: "Waiting for merge checks" }
        : { placement: "recent", label: "Waiting for merge checks", tone: "muted" };
    case "merge_requested": return { placement: "recent", label: "Merge requested", tone: "info" };
    case "queued": return { placement: "recent", label: "Queued", tone: "ok" };
    case "merged": return { placement: "recent", label: "Merged", tone: "ok" };
    case "queue_unconfirmed": return { placement: "attention", label: "Queue status unconfirmed", tone: "warn" };
    case "queue_unavailable": return { placement: "attention", label: "GitHub queue unavailable", tone: "warn" };
    default: return { placement: "attention", label: "Delivery status unavailable", tone: "muted" };
  }
}

export interface ManagedDeliveryActivity {
  targets: readonly ManagedDeliveryTarget[];
  cards: readonly DeliveryCard[];
  pendingCount: number;
  loading: boolean;
  replaces: (issue: string | null | undefined, pr: string | null | undefined, head: string | null | undefined) => boolean;
  refresh: (target: ManagedDeliveryTarget) => void;
}

async function inspect(target: ManagedDeliveryTarget): Promise<DeliverySnapshot | null> {
  try {
    const gate = await api.approvalGate(target.repo, target.pr, { issue: target.issue, project: target.project });
    if (
      isApproveCardView(gate) &&
      gate.issue === target.issue && gate.project === target.project &&
      gate.repo.toLowerCase() === target.repo && gate.pr === target.pr &&
      /^[0-9a-f]{40}$/.test(gate.details.head_sha) &&
      (gate.details.live_head_sha ?? gate.details.head_sha) === gate.details.head_sha &&
      gate.managed_review && Array.isArray(gate.managed_review.slots)
    ) {
      return { head: gate.details.head_sha, review: gate.managed_review, wasEjected: gate.state === "ejected" };
    }
  } catch {
    // A failed live check is not approval readiness.
  }
  return null;
}

export function useManagedDeliveryActivity(
  candidates: readonly ManagedDeliveryTarget[] | undefined,
  active: boolean,
  onReady: (ready: readonly { issue: string; phase: "ready_for_approval" | "ready_to_queue" }[]) => void,
): ManagedDeliveryActivity {
  const targets = candidates ?? NO_DELIVERY_TARGETS;
  const [snapshots, setSnapshots] = useState<Map<string, DeliverySnapshot | null>>(() => new Map());
  const refreshRef = useRef<(target: ManagedDeliveryTarget) => void>(() => {});
  const readTargets = useEffectEvent(() => targets);
  const notify = useEffectEvent(onReady);
  const scope = targets.map(deliveryTargetKey).join("\n");

  useEffect(() => {
    const eligible = readTargets();
    if (!eligible.length) {
      setSnapshots((current) => current.size > 0 ? new Map() : current);
      return;
    }
    const keys = new Set(eligible.map(deliveryTargetKey));
    setSnapshots((current) => new Map([...current].filter(([key]) => keys.has(key))));
    if (!active) return onPrivateReadsPaused(() => setSnapshots(new Map()));
    let epoch = 0;
    let disposed = false;
    let inFlight = false;
    let cursor = 0;
    let initialBatches = Math.min(2, Math.ceil(eligible.length / READS_PER_POLL));
    let priority: ManagedDeliveryTarget | undefined;
    const read = async () => {
      if (inFlight || !privateReadsAllowed() || (document.hidden && !priority)) return;
      const selected = priority;
      priority = undefined;
      const offset = cursor;
      if (!selected && initialBatches > 0) initialBatches--;
      if (!selected) cursor = (cursor + READS_PER_POLL) % eligible.length;
      const batch = selected ? [selected] : Array.from(
        { length: Math.min(READS_PER_POLL, eligible.length) },
        (_, index) => eligible[(offset + index) % eligible.length]!,
      );
      const fence = epoch;
      inFlight = true;
      const result = await Promise.all(batch.map(async (target) => ({ target, snapshot: await inspect(target) })));
      inFlight = false;
      if (disposed) return;
      if (fence === epoch && privateReadsAllowed()) {
        setSnapshots((current) => {
          const next = new Map(current);
          for (const { target, snapshot } of result) next.set(deliveryTargetKey(target), snapshot);
          return next;
        });
        const ready = result.flatMap(({ target, snapshot }) => {
          const phase = snapshot?.review.phase;
          if (!snapshot || (phase !== "ready_for_approval" && phase !== "ready_to_queue")) return [];
          const noticeKey = `${deliveryTargetKey(target)}\t${snapshot.head}\t${phase}`;
          if (announced.has(noticeKey)) return [];
          announced.add(noticeKey);
          return [{ issue: target.issue, phase: phase === "ready_to_queue" ? "ready_to_queue" as const : "ready_for_approval" as const }];
        });
        if (ready.length) notify(ready);
      }
      if (priority || initialBatches > 0) void read();
    };
    const tick = () => { void read(); };
    refreshRef.current = (target) => {
      if (!keys.has(deliveryTargetKey(target))) return;
      priority = target;
      tick();
    };
    const stop = onPrivateReadsPaused(() => {
      epoch++;
      priority = undefined;
      cursor = 0;
      setSnapshots(new Map());
    });
    const timer = window.setInterval(tick, POLL_MS);
    document.addEventListener("visibilitychange", tick);
    tick();
    return () => {
      disposed = true;
      refreshRef.current = () => {};
      stop();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [scope, active]);

  return useMemo(() => {
    const cards: DeliveryCard[] = [];
    const readyHeads = new Map<string, string>();
    let loading = false;
    let pendingCount = 0;
    for (const target of targets) {
      const key = deliveryTargetKey(target);
      const snapshot = snapshots.get(key);
      if (snapshot === undefined) {
        loading = true;
        continue;
      }
      const slots = snapshot?.review.slots ?? [];
      const phase = snapshot?.review.phase ?? "unavailable";
      if (snapshot && (phase === "ready_for_approval" || phase === "ready_to_queue")) {
        readyHeads.set(`${target.issue}\t${target.repo}#${target.pr}`, snapshot.head);
      }
      const status = deliveryCardStatus(phase, slots.length > 0 && slots.every((slot) => slot.status === "pass"), snapshot?.wasEjected ?? false);
      let at = 0;
      if (phase !== "merged" && phase !== "queued" && phase !== "merge_requested") {
        for (const slot of slots) at = Math.max(at, slot.at ?? 0);
      }
      cards.push({ kind: "managed_delivery", key, target, head: snapshot?.head ?? null, at, ...status });
      if (status.placement !== "recent") pendingCount++;
    }
    return {
      targets, cards, pendingCount, loading,
      replaces(issue, pr, head) {
        if (!issue || !pr || !head || readyHeads.size === 0) return false;
        const parsed = prTarget(pr);
        return parsed !== null &&
          readyHeads.get(`${issue}\t${parsed.repo.toLowerCase()}#${parsed.number}`) === head.toLowerCase();
      },
      refresh: (target) => refreshRef.current(target),
    };
  }, [targets, snapshots]);
}
