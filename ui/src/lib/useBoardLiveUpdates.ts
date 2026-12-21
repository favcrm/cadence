import { useEffect, useRef, type RefObject } from "react";
import { laneFollowsStream } from "../features/issues/model";
import { noteThreadsChanged } from "../features/threads/threadsClient";
import { agentRowForEvent } from "./agentOn";
import { LiveUpdates, patchRows } from "./liveUpdates";
import { noteMasterChanged } from "./masterChanged";
import { applyIssueCollectionChange, cache, noteRelationChange, resources, type MyWorkList } from "./resources";
import { buildChanged, serverBuild, subscribeSse, UI_BUILD } from "./sse";
import type { Agent, AgentsPayload, IssueCard, IssueDetail, LinkRef } from "./types";

// Give boot or scope reconciliation at most one interactive response interval.
const SEARCH_RECONCILE_MS = 100;

// A linked target can move or change title without changing the source card.
// Expand a burst once, only for open details and only from the original events.
function expandIssueChanges(pending: Set<string>) {
  const changed = new Set<string>();
  for (const key of pending) {
    if (key.startsWith("issue:")) changed.add(key.slice(6));
  }
  if (!changed.size) return;
  const affected = (ref: LinkRef) => changed.has(ref.id);
  const linked = (data: IssueDetail | null) => data?.links && Object.values(data.links).some((refs) =>
    Array.isArray(refs) ? refs.some(affected) : refs && affected(refs),
  );
  cache.forEachResource<IssueDetail>("issue", (resource, id) => {
    if (!id || changed.has(id) || !resource.observed()) return;
    const { data, inFlight } = resource.get();
    if (linked(data)) {
      pending.add(`issue:${id}`);
    } else if (inFlight) {
      // An outstanding GET can introduce new links even on a warm refresh.
      // Join that read; unrelated frames must not keep a slow board polling.
      void resource.refresh().then(() => {
        if (resource.observed() && linked(resource.settledData())) void resource.invalidate();
      });
    }
  });
}

export function useBoardLiveUpdates(
  reconcile: () => void,
  invalidatePersonal: () => void,
  overviewWantedRef: RefObject<boolean>,
  mergePersonalCard: (previous: MyWorkList, card: IssueCard) => MyWorkList,
  setPartialUpdates: (partial: boolean) => void,
  setStreamHealthy: (healthy: boolean) => void,
  setNativeStaleBuild?: (build: string | null) => void,
): RefObject<{ healthy: () => boolean } | null> {
  const liveUpdates = useRef<LiveUpdates | null>(null);
  useEffect(() => {
    const { issues, projects } = resources;
    // Give the initial stream a chance to establish its baseline before
    // starting a lookup. An unavailable feed must never block direct search.
    let releaseTimer: ReturnType<typeof setTimeout> | undefined;
    const release = () => {
      clearTimeout(releaseTimer);
      releaseTimer = undefined;
      issues.setBatchPending(false);
    };
    issues.setBatchPending(true);
    const releaseUnconfirmed = () => {
      issues.markInvalid();
      release();
    };
    releaseTimer = setTimeout(releaseUnconfirmed, SEARCH_RECONCILE_MS);

    // A hosted issues+projects frame already revalidates the catalog. Native
    // aggregates can change membership alone, including empty -> restored.
    let previous = projects.get().data;
    let scopePending = false;
    let projectOnly = false;
    let queued = false;
    let uncertain = !!projects.get().error;
    const stopScope = projects.watch(() => {
      const { data, error, inFlight } = projects.get();
      if (inFlight) return;
      const prior = previous;
      previous = error ? null : data;
      // Even a combined frame uses independent snapshots. A later membership
      // change invalidates ranking, but must not download the full list again.
      if (error || !data || uncertain || (!prior && scopePending)) {
        issues.markInvalid();
      } else if (prior && prior !== data) {
        const keys = new Set(data.map((project) => project.key));
        if (keys.size !== prior.length || prior.some((project) => !keys.has(project.key))) {
          issues.markInvalid();
        }
      } else if (!prior) {
        const keys = new Set(data.map((project) => project.key));
        if (issues.get().data?.some((row) => !keys.has(row.project))) issues.markInvalid();
      }
      uncertain = !!error || !data;
      if (scopePending && !queued) release();
      scopePending = false;
      projectOnly = false;
    });
    const updates = new LiveUpdates({
      resync: reconcile,
      expandIssueChanges,
      onDegraded: setPartialUpdates,
      onIssueBatch: (keys) => {
        queued = keys === null;
        if (!keys) {
          clearTimeout(releaseTimer);
          issues.setBatchPending(true);
          return;
        }
        if (keys.has("projects")) {
          scopePending = projects.get().inFlight;
          projectOnly = !keys.has("issues");
          if (!keys.has("issues") && !scopePending) issues.markInvalid();
        }
        if (scopePending && projectOnly && !keys.has("issues")) {
          // A fast metadata-only update retains the warm list. If scope is
          // slow, use the independently authorized endpoint instead.
          releaseTimer = setTimeout(releaseUnconfirmed, SEARCH_RECONCILE_MS);
        } else release();
      },
      invalidate: (key) => {
        // Main refetches the lane store when a frame names issue, agents,
        // or jobs. Entity patches queue that through LiveUpdates; legacy
        // resource names still have to.
        if (laneFollowsStream([key])) cache.invalidate("lane");
        if (key === "issues" || key === "issue" || key === "agents") invalidatePersonal();
        if (key === "threads") noteThreadsChanged();
        if (key === "master") noteMasterChanged();
        if (key === "overview" && !overviewWantedRef.current) {
          resources.overview.markInvalid();
        } else cache.invalidate(key);
      },
      patch: (event, data) => {
        if (event.type === "issue") {
          const card = data.issue as IssueCard | undefined;
          if (typeof data.id !== "string" || (data.op !== "upsert" && data.op !== "delete") ||
              (data.op === "upsert" && (card?.id !== data.id || typeof card.project !== "string"))) {
            reconcile(); return;
          }
          // Fence a pending ID-only navigation immediately, before the batch
          // invalidates observed details. Do not instantiate an unused store.
          cache.peek(`issue:${data.id}`)?.markInvalid();
          noteRelationChange(data.id, data.op === "delete" ? null : card!.project);
          applyIssueCollectionChange(data.op === "delete"
            ? { type: "delete", id: data.id }
            : { type: "upsert", card: card! });
          resources.myWork.mutate((body) => data.op === "delete"
            ? { ...body, issues: body.issues.filter((row) => row.id !== data.id) }
            : mergePersonalCard(body, card!));
          invalidatePersonal();
        } else if (event.type === "agent") {
          if (typeof data.id !== "string" || !["upsert", "delete"].includes(String(data.op)) ||
              (data.op === "upsert" && (!data.agent || typeof data.agent !== "object"))) {
            reconcile(); return;
          }
          if (resources.agents.get().data === null) {
            void resources.agents.invalidate();
          } else resources.agents.mutate((value) => ({ ...value,
            agents: patchRows(
              value.agents,
              data.id as string,
              data.op,
              // A delete tombstone is { op, id } with no row; only an upsert
              // carries a row worth normalizing.
              agentRowForEvent(data.op as "upsert" | "delete", data.agent as Agent | undefined) as Agent,
              (row) => row.alias,
            ),
          }));
        } else {
          if (!data.by_issue || !data.daemon || !("totals" in data)) { reconcile(); return; }
          resources.agents.mutate((value) => ({ ...value,
            daemon: data.daemon as AgentsPayload["daemon"],
            totals: data.totals as AgentsPayload["totals"],
            by_issue: data.by_issue as AgentsPayload["by_issue"],
            profiles: Array.isArray(data.profiles) ? (data.profiles as AgentsPayload["profiles"]) : value.profiles,
            feed_items: Array.isArray(data.feed_items) ? (data.feed_items as AgentsPayload["feed_items"]) : value.feed_items,
          }));
          // Issue-page lane stores depend on runtime state, including
          // changes which leave their issue card unchanged.
          // LiveUpdates batches the dependent lane invalidation.
        }
      },
    });
    liveUpdates.current = updates;
    const sub = subscribeSse({
      url: "/api/stream?entities=1&accept_degraded=1",
      events: ["hello", "heartbeat", "issues", "agents", "jobs", "monitoring", "issue", "agent", "agent_meta", "plan", "aggregates", "threads", "master"],
      onEvent: (event) => {
        updates.event(event);
        setStreamHealthy(updates.healthy());
      },
      onOpen: () => {
        issues.streamConnected = true;
        updates.opened();
        release();
      },
      onError: (state) => {
        // A revoked project grant can close the stream without an issue frame.
        if (state === "reconnecting") {
          issues.streamConnected = false;
          releaseUnconfirmed();
        }
        updates.failed();
        setStreamHealthy(false);
      },
      onBuild: setNativeStaleBuild
        ? (server) => setNativeStaleBuild(buildChanged(server, UI_BUILD) ? server : null)
        : undefined,
      probeBuild: setNativeStaleBuild ? serverBuild : undefined,
    });
    return () => {
      updates.close();
      stopScope();
      issues.streamConnected = false;
      release();
      sub.close();
      if (liveUpdates.current === updates) liveUpdates.current = null;
      setStreamHealthy(false);
    };
  }, [reconcile, invalidatePersonal, overviewWantedRef, mergePersonalCard, setPartialUpdates, setStreamHealthy, setNativeStaleBuild]);

  return liveUpdates;
}
