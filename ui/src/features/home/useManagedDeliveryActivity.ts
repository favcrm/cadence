import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { api, type HostedManagedReview } from "../../lib/api";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed } from "../../lib/privateSession";
import type { ManagedDeliveryTarget } from "../../lib/types";
import { prTarget } from "./ApproveHead";
import { isApproveCardView } from "./HostedMergeGate";
import type { RailTone } from "./railModel";

const POLL_MS = 45_000;
const READS_PER_POLL = 3;
const SLOW_READ_MS = 400;
const GATE_TIMEOUT_MS = 12_000;
const announced = new Set<string>();
onPrivateSessionReset(() => announced.clear());

export const deliveryTargetKey = ({ project, issue, repo, pr }: ManagedDeliveryTarget) =>
  `${project}\t${issue}\t${repo}\t${pr}`;

type DeliverySnapshot = { head: string; review: HostedManagedReview; wasEjected: boolean };
const NO_DELIVERY_TARGETS: readonly ManagedDeliveryTarget[] = [];
const NO_KEYS: ReadonlySet<string> = new Set();

type DeliveryReadFailure = { target: ManagedDeliveryTarget; retrying: boolean };

type DeliveryCard = {
  kind: "managed_delivery";
  key: string;
  target: ManagedDeliveryTarget;
  head: string;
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
): Pick<DeliveryCard, "placement" | "label" | "tone" | "live" | "summary"> | null {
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
    default: return null;
  }
}

export interface ManagedDeliveryActivity {
  targets: readonly ManagedDeliveryTarget[];
  cards: readonly DeliveryCard[];
  pendingCount: number;
  hasUncheckedTargets: boolean;
  slowReadCount: number;
  failures: readonly DeliveryReadFailure[];
  replaces: (issue: string | null | undefined, pr: string | null | undefined, head: string | null | undefined) => boolean;
  refresh: (target: ManagedDeliveryTarget) => void;
}

async function inspect(target: ManagedDeliveryTarget, signal: AbortSignal): Promise<DeliverySnapshot | null> {
  try {
    const gate = await api.approvalGate(target.repo, target.pr, { issue: target.issue, project: target.project }, signal);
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
  const [slowKeys, setSlowKeys] = useState(NO_KEYS);
  const [refreshingKeys, setRefreshingKeys] = useState(NO_KEYS);
  const refreshRef = useRef<(target: ManagedDeliveryTarget) => void>(() => {});
  const readTargets = useEffectEvent(() => targets);
  const notify = useEffectEvent(onReady);
  const scope = targets.map(deliveryTargetKey).join("\n");

  useEffect(() => {
    setSlowKeys(NO_KEYS);
    setRefreshingKeys(NO_KEYS);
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
    let request: AbortController | undefined;
    let cursor = 0;
    const startupBatches = Math.min(2, Math.ceil(eligible.length / READS_PER_POLL));
    let initialBatches = startupBatches;
    const priority = new Map<string, ManagedDeliveryTarget>();
    const refreshing = new Set<string>();
    const read = async () => {
      if (request || !privateReadsAllowed() || (document.hidden && !priority.size)) return;
      const selected = priority.entries().next().value;
      let batch: readonly ManagedDeliveryTarget[];
      if (selected) {
        priority.delete(selected[0]);
        batch = [selected[1]];
      } else {
        if (initialBatches > 0) initialBatches--;
        batch = eligible.slice(cursor, cursor + READS_PER_POLL);
        cursor = (cursor + batch.length) % eligible.length;
      }
      const fence = epoch;
      const controller = new AbortController();
      request = controller;
      const current = () => !disposed && fence === epoch && privateReadsAllowed();
      const pending = new Set(batch.map(deliveryTargetKey));
      let slow = false;
      const slowTimer = window.setTimeout(() => {
        if (!current()) return;
        slow = true;
        setSlowKeys(new Set(pending));
      }, SLOW_READ_MS);
      // One deadline bounds the batch; each response is published independently.
      const deadline = window.setTimeout(() => controller.abort(), GATE_TIMEOUT_MS);
      controller.signal.addEventListener("abort", () => {
        window.clearTimeout(slowTimer);
        window.clearTimeout(deadline);
      }, { once: true });
      const ready: { issue: string; phase: "ready_for_approval" | "ready_to_queue"; noticeKey: string }[] = [];
      await Promise.all(batch.map(async (target) => {
        const key = deliveryTargetKey(target);
        const snapshot = await inspect(target, controller.signal);
        if (!current()) return;
        pending.delete(key);
        if (slow) setSlowKeys(pending.size ? new Set(pending) : NO_KEYS);
        setSnapshots((previous) => new Map(previous).set(key, snapshot));
        if (!priority.has(key) && refreshing.delete(key)) {
          setRefreshingKeys(refreshing.size ? new Set(refreshing) : NO_KEYS);
        }
        const phase = snapshot?.review.phase;
        if (snapshot && (phase === "ready_for_approval" || phase === "ready_to_queue")) {
          ready.push({
            issue: target.issue,
            phase: phase === "ready_to_queue" ? "ready_to_queue" : "ready_for_approval",
            noticeKey: `${key}\t${snapshot.head}\t${phase}`,
          });
        }
      }));
      window.clearTimeout(slowTimer);
      window.clearTimeout(deadline);
      request = undefined;
      if (disposed) return;
      if (current() && ready.length) {
        const fresh = ready.filter(({ noticeKey }) => {
          if (announced.has(noticeKey)) return false;
          announced.add(noticeKey);
          return true;
        });
        if (fresh.length) notify(fresh);
      }
      if (priority.size || initialBatches > 0) void read();
    };
    const tick = () => { void read(); };
    refreshRef.current = (target) => {
      const key = deliveryTargetKey(target);
      if (!keys.has(key) || !privateReadsAllowed()) return;
      priority.set(key, target);
      if (!refreshing.has(key)) {
        refreshing.add(key);
        setRefreshingKeys(new Set(refreshing));
      }
      tick();
    };
    const stop = onPrivateReadsPaused(() => {
      epoch++;
      request?.abort();
      priority.clear();
      refreshing.clear();
      cursor = 0;
      initialBatches = startupBatches;
      setSlowKeys(NO_KEYS);
      setRefreshingKeys(NO_KEYS);
      setSnapshots(new Map());
    });
    const timer = window.setInterval(tick, POLL_MS);
    document.addEventListener("visibilitychange", tick);
    tick();
    return () => {
      disposed = true;
      request?.abort();
      refreshRef.current = () => {};
      stop();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [scope, active]);

  return useMemo(() => {
    const cards: DeliveryCard[] = [];
    const failures: DeliveryReadFailure[] = [];
    const readyHeads = new Map<string, string>();
    let hasUncheckedTargets = false;
    let slowReadCount = 0;
    let pendingCount = 0;
    for (const target of targets) {
      const key = deliveryTargetKey(target);
      const snapshot = snapshots.get(key);
      if (snapshot === undefined) {
        hasUncheckedTargets = true;
        if (slowKeys.has(key)) slowReadCount++;
        continue;
      }
      const status = snapshot && deliveryCardStatus(
        snapshot.review.phase,
        snapshot.review.slots.length > 0 && snapshot.review.slots.every((slot) => slot.status === "pass"),
        snapshot.wasEjected,
      );
      if (!snapshot || !status) {
        failures.push({ target, retrying: refreshingKeys.has(key) });
        continue;
      }
      const { phase, slots } = snapshot.review;
      if (phase === "ready_for_approval" || phase === "ready_to_queue") {
        readyHeads.set(`${target.issue}\t${target.repo}#${target.pr}`, snapshot.head);
      }
      let at = 0;
      if (phase !== "merged" && phase !== "queued" && phase !== "merge_requested") {
        for (const slot of slots) at = Math.max(at, slot.at ?? 0);
      }
      cards.push({ kind: "managed_delivery", key, target, head: snapshot.head, at, ...status });
      if (status.placement !== "recent") pendingCount++;
    }
    return {
      targets, cards, pendingCount, hasUncheckedTargets, slowReadCount, failures,
      replaces(issue, pr, head) {
        if (!issue || !pr || !head || readyHeads.size === 0) return false;
        const parsed = prTarget(pr);
        return parsed !== null &&
          readyHeads.get(`${issue}\t${parsed.repo.toLowerCase()}#${parsed.number}`) === head.toLowerCase();
      },
      refresh: (target) => refreshRef.current(target),
    };
  }, [targets, snapshots, slowKeys, refreshingKeys]);
}
