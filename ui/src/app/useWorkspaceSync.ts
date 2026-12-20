import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { api } from "../lib/api";
import { RESOURCE_NAMES } from "../lib/cache";
import { noteMasterChanged } from "../lib/masterChanged";
import { privateReadsAllowed, privateSessionGeneration } from "../lib/privateSession";
import { cache, resources } from "../lib/resources";
import type { Route, Screen } from "../lib/router";
import type { Health } from "../lib/types";
import { useBoardLiveUpdates } from "../lib/useBoardLiveUpdates";
import type { SubscribeVerifiedTick } from "../features/auth/AuthBoundary";
import { documentsProbe } from "../features/documents/documentsProbe";
import { refreshIssueIds } from "../features/issues/model";
import { noteThreadsChanged } from "../features/threads/threadsClient";
import { mergePersonalCard } from "./lazyRoutes";

export interface UseWorkspaceSyncOptions {
  route: Route;
  screen: Screen;
  openId: string | null;
  hostedBoard: boolean;
  documentsHosted: boolean;
  metaHosted: boolean;
  recheck: () => Promise<boolean>;
  subscribeVerifiedTick: SubscribeVerifiedTick;
  personalWantedRef: RefObject<boolean>;
  invalidatePersonal: () => void;
  onNativeStaleBuild?: (build: string | null) => void;
}

/** Coordinates workspace boot reads, SSE reconciliation, and focus/poll recovery. */
export function useWorkspaceSync({
  route,
  screen,
  openId,
  hostedBoard,
  documentsHosted,
  metaHosted,
  recheck,
  subscribeVerifiedTick,
  personalWantedRef,
  invalidatePersonal,
  onNativeStaleBuild,
}: UseWorkspaceSyncOptions) {
  const [health, setHealth] = useState<Health | null | "unavailable">(null);
  const [partialUpdates, setPartialUpdates] = useState(false);
  const [streamHealthy, setStreamHealthy] = useState(false);

  // Home and Apps consume the overview payload.
  const overviewWanted = screen === "home" || screen === "apps";
  const overviewWantedRef = useRef(overviewWanted);
  overviewWantedRef.current = overviewWanted;

  // The peek's id and the issue page's id, read through refs so the
  // stream and poll handlers stay stable. The page clears `openId`, so
  // the fallback has to name the id on screen or that detail goes stale
  // while `/api/stream` is down.
  const openIdRef = useRef(openId);
  openIdRef.current = openId;
  const pageIssueRef = useRef<string | null>(route.screen === "issue" ? route.id : null);
  pageIssueRef.current = route.screen === "issue" ? route.id : null;
  const hostedRef = useRef(metaHosted);
  hostedRef.current = metaHosted;

  const loadDetail = useCallback((force = true) => {
    for (const id of refreshIssueIds(openIdRef.current, pageIssueRef.current)) {
      if (force) {
        void resources.issue(id).invalidate();
        if (!hostedRef.current) void resources.lane(id).invalidate();
      } else {
        void resources.issue(id).revalidate();
        if (!hostedRef.current) void resources.lane(id).revalidate();
      }
    }
    // The peek's quick actions need a current membership too, so a refresh
    // recovers a failed membership read without reopening the peek.
    if (personalWantedRef.current && openIdRef.current) {
      if (force) void resources.myWorkIssue(openIdRef.current).invalidate();
      else void resources.myWorkIssue(openIdRef.current).revalidate();
    }
  }, [personalWantedRef]);

  useEffect(() => {
    if (openId) void resources.issue(openId).revalidate();
  }, [openId]);

  // The overview costs a daemon probe + gh cache read (~seconds), so it
  // is fetched only while a screen that reads it is on screen —
  // revalidated when that screen comes back, painting the last payload
  // meanwhile. Requests coalesce.
  useEffect(() => {
    if (overviewWanted) void resources.overview.revalidate();
  }, [overviewWanted]);

  // Bootstrap is owned by AuthBoundary. A private refresh first verifies
  // the current session; failed verification pauses this entire Activity.
  const healthRequest = useRef(0);
  const initialRouteRef = useRef(route);
  const deferredBootTimer = useRef<number | null>(null);
  const deferredBootUnsub = useRef<(() => void) | null>(null);
  useEffect(() => () => {
    if (deferredBootTimer.current !== null) window.clearTimeout(deferredBootTimer.current);
    deferredBootUnsub.current?.();
  }, []);

  // A project-only stream update can archive/restore a whole set of tickets.
  // Changes to counts or other project metadata must not refetch the catalog.
  useEffect(() => {
    const issues = resources.issues;
    let previous = resources.projects.get().data;
    let uncertain = !!resources.projects.get().error;
    let stopPending: (() => void) | undefined;
    const stopProjects = resources.projects.watch(() => {
      const { data: next, error, inFlight } = resources.projects.get();
      if (inFlight || !privateReadsAllowed()) return;
      if (error || !next) {
        stopPending?.();
        uncertain = true;
        issues.markInvalid();
        return;
      }
      if (!uncertain && next === previous) return;
      const prior = previous;
      previous = next;
      const keys = new Set(next.map((project) => project.key));
      if (!uncertain && prior && prior.length === keys.size && prior.every((project) => keys.has(project.key))) return;
      stopPending?.();
      const initial = !prior && !uncertain;
      const oldKeys = prior && new Set(prior.map((project) => project.key));
      uncertain = false;
      cache.forEachResource("issues", (list, project) => {
        if (project !== null) {
          if (oldKeys ? keys.has(project) === oldKeys.has(project) : keys.has(project)) return;
        } else if (initial) {
          // Boot reads run in parallel. Compare once both snapshots arrive;
          // never clear invalidation fences set by a newer search or stream.
          const reconcile = () => {
            const { data, inFlight } = issues.get();
            if (inFlight) return;
            stopPending?.();
            stopPending = undefined;
            if (data?.some((row) => !keys.has(row.project))) {
              issues.reset();
              if (issues.observed()) void issues.refresh();
            }
          };
          if (issues.get().inFlight) stopPending = issues.watch(reconcile);
          else reconcile();
          return;
        }
        list.reset();
        if (list.observed()) void list.refresh();
      });
    });
    return () => {
      stopProjects();
      stopPending?.();
    };
  }, []);

  const runWorkspaceWave = useCallback((generation: number, force: boolean) => {
    if (!privateReadsAllowed() || generation !== privateSessionGeneration()) return;
    const healthProbe = ++healthRequest.current;
    api.health()
      .then((next) => {
        if (healthProbe === healthRequest.current) setHealth(next);
      })
      .catch(() => {
        if (healthProbe === healthRequest.current) setHealth("unavailable");
      });
    void resources.projects.refresh();
    // Refresh visible lists, including independently mounted consumers. Unlike
    // invalidation, explicit refresh joins a request that's already in flight.
    cache.forEachResource("issues", (list, project) => {
      if (list.observed()) void list.refresh();
      else if (project === null && force) list.markInvalid();
    });
    void resources.agents.refresh();
    // A remounted boot effect can follow the route's settled Overview read.
    if (overviewWantedRef.current) void (force ? resources.overview.refresh() : resources.overview.revalidate());
    if (personalWantedRef.current) void resources.myWork.refresh();
    // CAD-2286: a probe that failed recovers on the routine recheck; a
    // latched `unavailable` answers from the store without a request.
    if (documentsHosted) void documentsProbe.revalidate();
  }, [documentsHosted, personalWantedRef]);

  const runRefreshReads = useCallback((generation: number, force = true, coldRoute: Route | null = null) => {
    if (!privateReadsAllowed() || generation !== privateSessionGeneration()) return;
    loadDetail(force);
    // CAD-3141: on a cold deep-link to an issue/approval URL, prioritize the issue +
    // approval request reads first and defer heavy workspace-wide list scans until the
    // initial issue read settles (or 1.5 s fallback) so they do not saturate the DO.
    if (coldRoute?.screen === "issue") {
      if (hostedRef.current && coldRoute.approvalId?.trim()) {
        void resources.approvalRequest(coldRoute.approvalId.trim()).revalidate();
      }
      const issueStore = resources.issue(coldRoute.id);
      const snap = issueStore.get();
      if (!snap.inFlight && snap.status !== "loading") {
        runWorkspaceWave(generation, force);
        return;
      }
      let flushed = false;
      const flush = () => {
        if (flushed) return;
        flushed = true;
        if (deferredBootTimer.current !== null) {
          window.clearTimeout(deferredBootTimer.current);
          deferredBootTimer.current = null;
        }
        deferredBootUnsub.current?.();
        deferredBootUnsub.current = null;
        runWorkspaceWave(generation, force);
      };
      deferredBootUnsub.current?.();
      deferredBootUnsub.current = issueStore.subscribe(() => {
        const next = issueStore.get();
        if (!next.inFlight && next.status !== "loading") flush();
      });
      if (deferredBootTimer.current !== null) window.clearTimeout(deferredBootTimer.current);
      deferredBootTimer.current = window.setTimeout(flush, 1_500);
      return;
    }
    runWorkspaceWave(generation, force);
  }, [loadDetail, runWorkspaceWave]);

  const runRefresh = useCallback((verifySession: boolean, force = true, coldRoute: Route | null = null) => {
    const generation = privateSessionGeneration();
    if (!verifySession) {
      runRefreshReads(generation, force, coldRoute);
      return;
    }
    void recheck().then((verified) => {
      if (!verified) return;
      runRefreshReads(generation, force, coldRoute);
    });
  }, [recheck, runRefreshReads]);

  const refresh = useCallback(() => {
    runRefresh(true);
  }, [runRefresh]);

  const initialMountGenRef = useRef<number | null>(privateReadsAllowed() ? privateSessionGeneration() : null);
  const initialReconcileGenRef = useRef<number | null>(privateReadsAllowed() ? privateSessionGeneration() : null);
  const bootedAtRef = useRef(Date.now());
  useEffect(() => {
    const generation = privateSessionGeneration();
    if (initialMountGenRef.current !== null && initialMountGenRef.current === generation && privateReadsAllowed()) {
      initialMountGenRef.current = null;
      runRefresh(false, false, initialRouteRef.current);
      return;
    }
    runRefresh(true, false, initialRouteRef.current);
  }, [runRefresh]);

  const reconcile = useCallback(() => {
    const generation = privateSessionGeneration();
    const isInitialBootReconcile =
      initialReconcileGenRef.current !== null &&
      initialReconcileGenRef.current === generation &&
      privateReadsAllowed();
    if (isInitialBootReconcile) {
      initialReconcileGenRef.current = null;
      // Initial mount already kicked off fresh reads for boot resources (`health`,
      // `projects`, `issues`, `agents`, `document-types`, `master`). When SSE
      // opens within 5s of mount, skip the duplicate post-open refetch wave.
      if (Date.now() - bootedAtRef.current < 5000) {
        // The stream starts at its current baseline, not at the boot GET.
        // Don't download the list twice; search uses scoped reads until a
        // post-subscription list replaces that unconfirmed snapshot. A
        // direct lookup on a detail route has no boot catalog to retire.
        const catalog = resources.issues.get();
        if (catalog.inFlight || catalog.data !== null) resources.issues.markInvalid();
        return;
      }
    }
    // A GET begun before subscription can still be in flight. Invalidate
    // before refresh so it schedules one trailing post-subscription read;
    // refresh alone would merely join the potentially stale request.
    for (const key of RESOURCE_NAMES) {
      if (key === "overview" && !overviewWantedRef.current) resources.overview.markInvalid();
      else cache.invalidate(key);
    }
    cache.invalidate("lane");
    invalidatePersonal();
    noteThreadsChanged();
    noteMasterChanged();
    if (isInitialBootReconcile) {
      runRefresh(false);
      return;
    }
    refresh();
  }, [refresh, runRefresh, invalidatePersonal]);

  const liveUpdates = useBoardLiveUpdates(
    reconcile, invalidatePersonal, overviewWantedRef, mergePersonalCard, setPartialUpdates, setStreamHealthy,
    onNativeStaleBuild,
  );

  // Full reads are recovery only: suppress them while named heartbeat
  // frames prove the stream healthy; reconnects resync immediately.
  useEffect(() => {
    const onFocus = () => {
      if (!liveUpdates.current?.healthy()) {
        setStreamHealthy(false);
        refresh();
      }
    };
    const tick = () => {
      if (document.visibilityState === "visible") onFocus();
    };
    const timer = hostedBoard ? undefined : setInterval(tick, 30_000);
    const unsubscribe = hostedBoard ? subscribeVerifiedTick((generation) => {
      if (liveUpdates.current?.healthy()) return;
      setStreamHealthy(false);
      runRefreshReads(generation);
    }) : undefined;
    addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearInterval(timer);
      unsubscribe?.();
      removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [hostedBoard, liveUpdates, refresh, runRefreshReads, subscribeVerifiedTick]);

  return {
    health,
    partialUpdates,
    streamHealthy,
    overviewWantedRef,
    openIdRef,
    refresh,
  };
}
