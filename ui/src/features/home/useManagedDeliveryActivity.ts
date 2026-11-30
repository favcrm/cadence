import { useEffect, useEffectEvent, useRef, useState } from "react";
import { api, type HostedManagedReview } from "../../lib/api";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed } from "../../lib/privateSession";
import type { ManagedDeliveryTarget } from "../../lib/types";
import { isApproveCardView } from "./HostedMergeGate";

const POLL_MS = 45_000;
const READS_PER_POLL = 3;
const announced = new Set<string>();
onPrivateSessionReset(() => announced.clear());

export const deliveryTargetKey = ({ project, issue, repo, pr }: ManagedDeliveryTarget) =>
  `${project}\t${issue}\t${repo}\t${pr}`;

type DeliverySnapshot = { head: string; review: HostedManagedReview; wasEjected: boolean };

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
  targets: readonly ManagedDeliveryTarget[],
  onReady: (ready: readonly { issue: string; phase: "ready_for_approval" | "ready_to_queue" }[]) => void,
) {
  const [snapshots, setSnapshots] = useState<Map<string, DeliverySnapshot | null>>(() => new Map());
  const refreshRef = useRef<(target: ManagedDeliveryTarget) => void>(() => {});
  const readTargets = useEffectEvent(() => targets);
  const notify = useEffectEvent(onReady);
  const scope = targets.map(deliveryTargetKey).join("\n");

  useEffect(() => {
    const eligible = readTargets();
    if (!eligible.length) return;
    const keys = new Set(eligible.map(deliveryTargetKey));
    setSnapshots((current) => new Map([...current].filter(([key]) => keys.has(key))));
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
  }, [scope]);

  return { snapshots, refresh: (target: ManagedDeliveryTarget) => refreshRef.current(target) };
}
