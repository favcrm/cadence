import { useEffect, useRef, type RefObject } from "react";
import { laneFollowsStream } from "../features/issues/model";
import { noteThreadsChanged } from "../features/threads/threadsClient";
import { agentRowForEvent } from "./agentOn";
import { LiveUpdates, patchRows } from "./liveUpdates";
import { noteMasterChanged } from "./masterChanged";
import { applyIssueCollectionChange, cache, resources, type MyWorkList } from "./resources";
import { buildChanged, serverBuild, subscribeSse, UI_BUILD } from "./sse";
import type { Agent, AgentsPayload, IssueCard, IssueDetail, LinkRef } from "./types";

// Never leave a known wrong href active until the next batch, including on Back.
// Keep the source and unrelated links warm. Only detail can confirm visibility
// in the new project; strip the old project rather than copying it from a card.
function retireRelationTargets(id: string, project: string | undefined) {
  const outdated = (ref: LinkRef | undefined) =>
    ref?.id === id && !ref.missing && (project === undefined || (ref.project && ref.project !== project));
  const retire = (ref: LinkRef): LinkRef =>
    project === undefined ? { id, missing: true } : { ...ref, project: undefined };
  cache.forEachResource<IssueDetail>("issue", (resource) => {
    const { data, inFlight } = resource.get();
    if (!data?.links) return;
    let next: IssueDetail["links"] | undefined;
    for (const key of ["parent", "duplicate_of"] as const) {
      const ref = data.links[key];
      if (ref && outdated(ref)) (next ??= { ...data.links })[key] = retire(ref);
    }
    for (const key of ["children", "blocked_by", "blocks", "relates", "duplicates"] as const) {
      const refs = data.links[key];
      if (refs?.some(outdated)) {
        (next ??= { ...data.links })[key] = refs.map((ref) => outdated(ref) ? retire(ref) : ref);
      }
    }
    if (!next) return;
    // A mutation fences older GETs. Don't schedule a trailing read off screen.
    if (inFlight && !resource.observed()) resource.pause();
    const links = next;
    resource.mutate((detail) => ({ ...detail, links }));
  });
}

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
    const updates = new LiveUpdates({
      resync: reconcile,
      expandIssueChanges,
      onDegraded: setPartialUpdates,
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
          retireRelationTargets(data.id, data.op === "delete" ? undefined : card!.project);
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
      onOpen: updates.opened,
      onError: () => {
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
      sub.close();
      if (liveUpdates.current === updates) liveUpdates.current = null;
      setStreamHealthy(false);
    };
  }, [reconcile, invalidatePersonal, overviewWantedRef, mergePersonalCard, setPartialUpdates, setStreamHealthy, setNativeStaleBuild]);

  return liveUpdates;
}
