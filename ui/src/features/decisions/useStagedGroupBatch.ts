import { useEffect, useMemo, useRef, useState } from "react";
import { partitionGroupQueue } from "./stagedBatchSelect";
import { titleOf } from "./stagedWrite";
import type { Attempt, DecideResult, DecisionsState, DecisionsStore, Verb } from "./useDecisions";

export function useStagedGroupBatch({
  decisions,
  store,
  queue,
  initialView,
  batchInPane,
  block,
  readOnly,
  busy,
  alive,
  t,
  onAt,
}: {
  decisions: DecisionsState;
  store: DecisionsStore;
  queue: readonly string[];
  initialView: "single" | "overview";
  batchInPane: boolean;
  block: string | null;
  readOnly: boolean;
  busy: Attempt | undefined;
  alive: { readonly current: boolean };
  t: (english: string) => string;
  onAt: (index: number) => void;
}) {
  const canShowGroupOverview = queue.length > 1 && !batchInPane;
  const groupSessionKey = `${initialView}:${batchInPane ? "pane" : "modal"}:${queue.join("\u0000")}`;
  const groupPartition = useMemo(
    () => (canShowGroupOverview ? partitionGroupQueue(queue, decisions) : { ready: [], guarded: [] }),
    [canShowGroupOverview, queue, decisions],
  );
  const canStartOverview = canShowGroupOverview && initialView === "overview" && groupPartition.ready.length > 0;
  const [batchView, setBatchView] = useState<"overview" | "single">(() =>
    canStartOverview ? "overview" : "single",
  );
  const [deselectedIds, setDeselectedIds] = useState<Set<string>>(() => new Set());
  const [batchRunning, setBatchRunning] = useState(false);
  const [batchOutcomes, setBatchOutcomes] = useState<Record<string, { verb: Verb; status: "running" | DecideResult }>>({});
  const [batchProgress, setBatchProgress] = useState<{
    verb: Verb;
    done: number;
    total: number;
    stoppedReason: string | null;
  } | null>(null);

  const canStartOverviewRef = useRef(canStartOverview);
  canStartOverviewRef.current = canStartOverview;
  const prevGroupSessionKey = useRef(groupSessionKey);
  useEffect(() => {
    if (prevGroupSessionKey.current === groupSessionKey) return;
    prevGroupSessionKey.current = groupSessionKey;
    setBatchView(canStartOverviewRef.current ? "overview" : "single");
    setDeselectedIds(new Set());
    setBatchRunning(false);
    setBatchOutcomes({});
    setBatchProgress(null);
  }, [groupSessionKey]);
  const readyRows = useMemo(() => {
    if (!canShowGroupOverview) return [];
    const out: typeof groupPartition.ready = [];
    const seen = new Set<string>();
    for (const item of groupPartition.ready) {
      seen.add(item.id);
      out.push(item);
    }
    for (const item of groupPartition.guarded) {
      if (batchOutcomes[item.id] !== undefined && !seen.has(item.id)) {
        out.push({ id: item.id, index: item.index, write: item.write });
      }
    }
    return out.sort((a, b) => a.index - b.index);
  }, [canShowGroupOverview, groupPartition, batchOutcomes]);
  const guardRows = useMemo(
    () => (canShowGroupOverview ? groupPartition.guarded.filter((item) => batchOutcomes[item.id] === undefined) : []),
    [canShowGroupOverview, groupPartition, batchOutcomes],
  );
  const pendingReadyRows = useMemo(
    () => readyRows.filter((item) => item.write?.status === "pending" && batchOutcomes[item.id] === undefined),
    [readyRows, batchOutcomes],
  );
  const selectedPending = useMemo(
    () => pendingReadyRows.filter((item) => !deselectedIds.has(item.id)),
    [pendingReadyRows, deselectedIds],
  );

  const toggleGroupItem = (itemId: string) => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(itemId)) next.delete(itemId);
      else next.add(itemId);
      return next;
    });
  };

  const selectAllReady = () => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds(new Set());
  };

  const clearAllReady = () => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds(new Set(pendingReadyRows.map((item) => item.id)));
  };

  const jumpToItem = (index: number) => {
    if (batchRunning) return;
    onAt(index);
    setBatchView("single");
  };

  const runGroupBatch = async (verb: Verb, clicks = 1) => {
    if (clicks > 1 || block !== null || readOnly || batchRunning || busy !== undefined) return;
    const targets = selectedPending.map((item) => ({
      id: item.id,
      label: item.write ? titleOf(item.write, t) : item.id,
    }));
    if (targets.length === 0) return;
    setBatchRunning(true);
    setBatchProgress({ verb, done: 0, total: targets.length, stoppedReason: null });
    let stopped: string | null = null;
    for (let i = 0; i < targets.length; i += 1) {
      if (!alive.current) return;
      const target = targets[i]!;
      setBatchOutcomes((prev) => ({ ...prev, [target.id]: { verb, status: "running" } }));
      const outcome = await store.decide(target.id, verb);
      if (!alive.current) return;
      setBatchOutcomes((prev) => ({ ...prev, [target.id]: { verb, status: outcome } }));
      if (outcome !== "decided") {
        stopped =
          outcome === "unconfirmed"
            ? t("Stopped on \"{title}\": outcome unconfirmed. Inspect it individually before continuing.").replace("{title}", target.label)
            : outcome === "elsewhere"
              ? t("Stopped on \"{title}\": already decided elsewhere.").replace("{title}", target.label)
              : outcome === "access"
                ? t("Only the workspace owner can decide this batch.")
                : outcome === "refused"
                  ? t("Stopped on \"{title}\": request was refused by the board.").replace("{title}", target.label)
                  : t("Decisions are currently unavailable.");
        setBatchProgress({ verb, done: i + 1, total: targets.length, stoppedReason: stopped });
        break;
      }
      setBatchProgress({ verb, done: i + 1, total: targets.length, stoppedReason: null });
    }
    if (alive.current) setBatchRunning(false);
  };

  return {
    canShowGroupOverview,
    batchView,
    setBatchView,
    deselectedIds,
    batchRunning,
    batchOutcomes,
    batchProgress,
    readyRows,
    guardRows,
    pendingReadyRows,
    selectedPending,
    toggleGroupItem,
    selectAllReady,
    clearAllReady,
    jumpToItem,
    runGroupBatch,
  };
}
