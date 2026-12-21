import { ApiError } from "../../lib/api";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import { sessionKey } from "../../lib/sessionKey";
import type { Agent } from "../../lib/types";
import { appExplorer, setHomeReadCoalescer } from "./workspaceAppExplorer";
import { applyHostedLifecycleToHome, applyHostedLifecycleToList, onAppsChanged, request, type CatalogCard, type FavoritesPayload, type HomeInstallation } from "./workspaceAppLifecycle";
import type { AppBinding, AppContext, AppEffect, Connection, Installation, WorkspaceRun } from "./workspaceAppsTypes";

// CAD-1137: in-memory per-session snapshot cache (cleared on session reset; expires after SNAPSHOT_TTL_MS).
export interface WorkspaceAppSnapshot {
  installation: Installation;
  contexts: AppContext[];
  bindings: AppBinding[];
  connections: Connection[];
  agents: Agent[];
  runs: WorkspaceRun[];
  effects: AppEffect[];
}

export const SNAPSHOT_TTL_MS = 10 * 60 * 1000;
const snapshots = new Map<string, { at: number; session: string | null; data: WorkspaceAppSnapshot }>();

/** The last snapshot for `installId` from this operator session, or null. */
export function readWorkspaceAppSnapshot(installId: string): WorkspaceAppSnapshot | null {
  const entry = snapshots.get(installId);
  if (!entry) return null;
  if (entry.session !== sessionKey() || Date.now() - entry.at > SNAPSHOT_TTL_MS) {
    snapshots.delete(installId);
    return null;
  }
  return entry.data;
}

/** Record the snapshot a successful read produced. */
export function writeWorkspaceAppSnapshot(installId: string, data: WorkspaceAppSnapshot, session = sessionKey(), generation = privateSessionGeneration()): void {
  if (session !== sessionKey() || generation !== privateSessionGeneration() || !privateReadsAllowed()) return;
  snapshots.set(installId, { at: Date.now(), session, data });
}

export type InFlightRead<T> = {
  installId: string;
  controller: AbortController;
  subscribers: number;
  settled: boolean;
  promise: Promise<T>;
};

const snapshotReads = new Map<string, InFlightRead<WorkspaceAppSnapshot>>();
const screenSnapshotReads = new Map<string, InFlightRead<WorkspaceAppSnapshot>>();
const scopeReads = new Map<string, InFlightRead<[Installation, AppContext[]]>>();
const appHomeReads = new Map<string, InFlightRead<HomeInstallation[]>>();
const appFavoritesReads = new Map<string, InFlightRead<FavoritesPayload>>();
const appCatalogReads = new Map<string, InFlightRead<CatalogCard[]>>();
export const installationListReads = new Map<string, InFlightRead<Installation[]>>();
let installationsEpoch = 0;
const homeReads = new Map<string, InFlightRead<{ installations: HomeInstallation[] }>>();
let snapshotEpoch = 0;

export function abortFlights<T>(reads: Map<string, InFlightRead<T>>): void {
  for (const flight of reads.values()) flight.controller.abort();
  reads.clear();
}

export function abortInstallFlights<T>(reads: Map<string, InFlightRead<T>>, installId: string): void {
  for (const [key, flight] of reads) {
    if (flight.installId === installId) {
      if (reads.get(key) === flight) reads.delete(key);
      flight.controller.abort();
    }
  }
}

/** Coalesce concurrent identical in-flight reads without retaining settled past receipts. */
export function coalesceInFlightRead<T>(
  reads: Map<string, InFlightRead<T>>,
  installId: string,
  loader: (signal: AbortSignal, requestSession: string | null, generation: number) => Promise<T>,
  signal?: AbortSignal,
): Promise<T> {
  if (signal?.aborted) return Promise.reject(new DOMException("The operation was aborted", "AbortError"));
  const requestSession = sessionKey();
  const generation = privateSessionGeneration();
  const epoch = snapshotEpoch;
  const key = JSON.stringify([installId, requestSession, generation]);
  let flight = reads.get(key);
  if (!flight) {
    const controller = new AbortController();
    const created: InFlightRead<T> = { installId, controller, subscribers: 0, settled: false, promise: Promise.resolve(null as never) };
    created.promise = (async () => {
      const value = await loader(controller.signal, requestSession, generation);
      if (controller.signal.aborted) throw new DOMException("The operation was aborted", "AbortError");
      if (epoch !== snapshotEpoch || requestSession !== sessionKey() || generation !== privateSessionGeneration() || !privateReadsAllowed()) {
        throw new ApiError("The session changed while loading this app", 401);
      }
      return value;
    })().finally(() => {
      created.settled = true;
      if (reads.get(key) === created) reads.delete(key);
    });
    flight = created;
    reads.set(key, flight);
  }
  const shared = flight;
  shared.subscribers += 1;
  return new Promise((resolve, reject) => {
    let released = false;
    const release = () => {
      if (released) return;
      released = true;
      signal?.removeEventListener("abort", abort);
      shared.subscribers -= 1;
      if (shared.subscribers === 0 && !shared.settled) {
        if (reads.get(key) === shared) reads.delete(key);
        shared.controller.abort();
      }
    };
    const abort = () => { release(); reject(new DOMException("The operation was aborted", "AbortError")); };
    signal?.addEventListener("abort", abort, { once: true });
    shared.promise.then(value => {
      if (released) return;
      release();
      if (epoch !== snapshotEpoch || shared.controller.signal.aborted) {
        reject(new DOMException("The private session changed", "AbortError"));
      } else {
        resolve(value);
      }
    }, error => { if (!released) { release(); reject(error); } });
  });
}

/** Forget one installation's snapshot (access refusal, removal). */
export function dropWorkspaceAppSnapshot(installId: string): void {
  snapshots.delete(installId);
  abortInstallFlights(snapshotReads, installId);
  abortInstallFlights(screenSnapshotReads, installId);
  abortInstallFlights(scopeReads, installId);
}

const prefetchingScopes = new Map<string, Promise<unknown>>();
const prefetching = new Map<string, Promise<unknown>>();

export interface WorkspaceAppsReadRpc {
  detail: (id: string, signal?: AbortSignal) => Promise<Installation>;
  contexts: (id: string, signal?: AbortSignal) => Promise<AppContext[]>;
  bindings: (id: string, contextId?: string, signal?: AbortSignal) => Promise<AppBinding[]>;
  runs: (id: string, contextId?: string, signal?: AbortSignal) => Promise<WorkspaceRun[]>;
  effects: (id: string, contextId?: string, signal?: AbortSignal) => Promise<AppEffect[]>;
  connections: (signal?: AbortSignal) => Promise<Connection[]>;
  agents: (signal?: AbortSignal) => Promise<Agent[]>;
  installations: (signal?: AbortSignal, shared?: boolean) => Promise<Installation[]>;
}

/** The `/api/app-installations` list, held the same way: the Apps
 *  screen paints the last read at once and refetches behind it. */
export const APP_CATALOG_TTL_MS = 5 * 60 * 1000;
let installationsSnapshot: { at: number; session: string | null; rows: Installation[] } | null = null;
let appHomeSnapshot: { at: number; session: string | null; authority: string; rows: HomeInstallation[] } | null = null;
let appFavoritesSnapshot: { at: number; session: string | null; data: FavoritesPayload } | null = null;
let appCatalogSnapshot: { at: number; session: string | null; cards: CatalogCard[] } | null = null;

export function createWorkspaceAppsSnapshotReaders(rpc: WorkspaceAppsReadRpc) {
  /** Concurrent `(detail, contexts)` scope reads share the in-flight request without retaining past receipts. */
  function readAppScopeFresh(installId: string, signal?: AbortSignal): Promise<[Installation, AppContext[]]> {
    return coalesceInFlightRead(
      scopeReads,
      installId,
      (sharedSignal) => Promise.all([
        rpc.detail(installId, sharedSignal),
        rpc.contexts(installId, sharedSignal),
      ]),
      signal,
    );
  }

/** Framed screen snapshot: reuses verified scope and skips `/api/agents` & `/api/connections`. */
  function readWorkspaceScreenSnapshotFresh(
    installId: string,
    scope: { installation: Installation; contexts: AppContext[] },
    signal?: AbortSignal,
  ): Promise<WorkspaceAppSnapshot> {
    return coalesceInFlightRead(
      screenSnapshotReads,
      installId,
      async (sharedSignal, requestSession, generation) => {
        const [bindings, runs, effects] = await Promise.all([
          rpc.bindings(installId, undefined, sharedSignal),
          rpc.runs(installId, undefined, sharedSignal),
          rpc.effects(installId, undefined, sharedSignal),
        ]);
        const existing = readWorkspaceAppSnapshot(installId);
        const data: WorkspaceAppSnapshot = {
          installation: scope.installation,
          contexts: scope.contexts,
          bindings,
          connections: existing?.connections ?? [],
          agents: existing?.agents ?? [],
          runs,
          effects,
        };
        writeWorkspaceAppSnapshot(installId, data, requestSession, generation);
        return data;
      },
      signal,
    );
  }

  /** The app page's reads, fired in parallel and stored as one snapshot. */
  function readWorkspaceAppSnapshotFresh(installId: string, signal?: AbortSignal): Promise<WorkspaceAppSnapshot> {
    return coalesceInFlightRead(
      snapshotReads,
      installId,
      async (sharedSignal, requestSession, generation) => {
        const [[installation, contexts], bindings, connections, agents, runs, effects] = await Promise.all([
          readAppScopeFresh(installId, sharedSignal),
          rpc.bindings(installId, undefined, sharedSignal),
          rpc.connections(sharedSignal),
          rpc.agents(sharedSignal),
          rpc.runs(installId, undefined, sharedSignal),
          rpc.effects(installId, undefined, sharedSignal),
        ]);
        const data = { installation, contexts, bindings, connections, agents, runs, effects };
        writeWorkspaceAppSnapshot(installId, data, requestSession, generation);
        return data;
      },
      signal,
    );
  }

/** Warm `(detail, contexts)` on sidebar hover/focus; joins an in-flight scope read. */
  function prefetchAppScope(installId: string): void {
    if (prefetchingScopes.has(installId)) return;
    const task = readAppScopeFresh(installId)
      .catch(() => null)
      .finally(() => { if (prefetchingScopes.get(installId) === task) prefetchingScopes.delete(installId); });
    prefetchingScopes.set(installId, task);
  }

/** Warm snapshot cache on hover/focus; joins an in-flight read and drops failures. */
  function prefetchWorkspaceApp(installId: string): void {
    if (prefetching.has(installId)) return;
    if (readWorkspaceAppSnapshot(installId) !== null) return;
    const task = readWorkspaceAppSnapshotFresh(installId)
      .catch(() => null)
      .finally(() => { if (prefetching.get(installId) === task) prefetching.delete(installId); });
    prefetching.set(installId, task);
  }

  /** Guard the installation read against session and mutation changes. */
  async function readInstallationsGuarded(signal?: AbortSignal, shared = false, storeSnapshot = true): Promise<Installation[]> {
    const requestSession = sessionKey();
    const generation = privateSessionGeneration();
    const epoch = snapshotEpoch;
    const listEpoch = installationsEpoch;
    const rows = await rpc.installations(signal, shared);
    if (signal?.aborted) throw new DOMException("The operation was aborted", "AbortError");
    if (listEpoch !== installationsEpoch || epoch !== snapshotEpoch || requestSession !== sessionKey() || generation !== privateSessionGeneration() || !privateReadsAllowed()) {
      throw new ApiError("The session changed while loading apps", 401);
    }
    if (storeSnapshot && Array.isArray(rows)) installationsSnapshot = { at: Date.now(), session: requestSession, rows };
    return rows;
  }

  return {
    readAppScopeFresh,
    readWorkspaceScreenSnapshotFresh,
    readWorkspaceAppSnapshotFresh,
    prefetchAppScope,
    prefetchWorkspaceApp,
    readInstallationsGuarded,
  };
}

export function readAppCatalogSnapshot(): CatalogCard[] | null {
  if (!appCatalogSnapshot || !privateReadsAllowed() || appCatalogSnapshot.session !== sessionKey() ||
      Date.now() - appCatalogSnapshot.at > APP_CATALOG_TTL_MS) {
    appCatalogSnapshot = null;
    return null;
  }
  return appCatalogSnapshot.cards;
}

/** Operator-only TTL-cached catalog read (5 min); drops on apps change, pause, or reset. */
export function readAppCatalogCached(signal?: AbortSignal): Promise<CatalogCard[]> {
  const cached = readAppCatalogSnapshot();
  if (cached !== null) return Promise.resolve(cached);
  return coalesceInFlightRead(
    appCatalogReads,
    "__app_catalog__",
    async (sharedSignal, requestSession) => {
      const res = await appExplorer.catalog(sharedSignal);
      const cards = Array.isArray(res.catalog) ? res.catalog : [];
      appCatalogSnapshot = { at: Date.now(), session: requestSession, cards };
      return cards;
    },
    signal,
  );
}

export function dropAppCatalogSnapshot(): void {
  appCatalogSnapshot = null;
  abortFlights(appCatalogReads);
}

export function readInstallationsSnapshot(): Installation[] | null {
  if (!installationsSnapshot || !privateReadsAllowed() || installationsSnapshot.session !== sessionKey() ||
      Date.now() - installationsSnapshot.at > SNAPSHOT_TTL_MS) return null;
  return installationsSnapshot.rows;
}

export function dropInstallationsSnapshot(): void {
  installationsSnapshot = null;
}

export function readAppHomeSnapshot(authority: string): HomeInstallation[] | null {
  if (!appHomeSnapshot || appHomeSnapshot.authority !== authority || !privateReadsAllowed() || appHomeSnapshot.session !== sessionKey() ||
      Date.now() - appHomeSnapshot.at > SNAPSHOT_TTL_MS) return null;
  return appHomeSnapshot.rows;
}

export function readAppHomeFresh(signal: AbortSignal | undefined, authority: "operator" | "member" | "viewer" | undefined): Promise<HomeInstallation[]> {
  return coalesceInFlightRead(
    appHomeReads,
    `__app_home__:${authority ?? "unknown"}`,
    async (sharedSignal, requestSession) => {
      const res = await appExplorer.home(sharedSignal, authority);
      const rows = res.installations;
      if (authority && Array.isArray(rows)) appHomeSnapshot = { at: Date.now(), session: requestSession, authority, rows };
      return rows;
    },
    signal,
  );
}

export function readAppFavoritesSnapshot(): FavoritesPayload | null {
  if (!appFavoritesSnapshot || !privateReadsAllowed() || appFavoritesSnapshot.session !== sessionKey() ||
      Date.now() - appFavoritesSnapshot.at > SNAPSHOT_TTL_MS) return null;
  return appFavoritesSnapshot.data;
}

export function readAppFavoritesFresh(signal?: AbortSignal): Promise<FavoritesPayload> {
  return coalesceInFlightRead(
    appFavoritesReads,
    "__app_favorites__",
    async (sharedSignal, requestSession) => {
      const data = await appExplorer.favorites(sharedSignal);
      if (data) appFavoritesSnapshot = { at: Date.now(), session: requestSession, data };
      return data;
    },
    signal,
  );
}

export function writeAppFavoritesSnapshot(data: FavoritesPayload): void {
  if (!privateReadsAllowed()) return;
  appFavoritesSnapshot = { at: Date.now(), session: sessionKey(), data };
}

onAppsChanged((change) => {
  dropAppCatalogSnapshot();
  installationsEpoch += 1;
  abortFlights(installationListReads);
  abortFlights(homeReads);
  abortFlights(appHomeReads);
  if (change) {
    const session = sessionKey();
    if (installationsSnapshot?.session === session) {
      installationsSnapshot.rows = applyHostedLifecycleToList(installationsSnapshot.rows, change)!;
    }
    if (appHomeSnapshot?.session === session && appHomeSnapshot.authority === "operator") {
      appHomeSnapshot.rows = applyHostedLifecycleToHome(appHomeSnapshot.rows, change)!;
    }
  } else dropInstallationsSnapshot();
});

setHomeReadCoalescer((authority, signal) =>
  coalesceInFlightRead(homeReads, authority, (sharedSignal) => request<{ installations: HomeInstallation[] }>("/api/app-home", sharedSignal), signal),
);

function clearInFlight(): void {
  abortFlights(installationListReads);
  abortFlights(homeReads);
  abortFlights(snapshotReads);
  abortFlights(screenSnapshotReads);
  abortFlights(scopeReads);
  abortFlights(appHomeReads);
  abortFlights(appFavoritesReads);
  dropAppCatalogSnapshot();
  prefetching.clear();
  prefetchingScopes.clear();
}

onPrivateReadsPaused(() => {
  snapshotEpoch += 1;
  clearInFlight();
});

onPrivateSessionReset(() => {
  clearInFlight();
  snapshots.clear();
  dropInstallationsSnapshot();
  appHomeSnapshot = null;
  appFavoritesSnapshot = null;
});
