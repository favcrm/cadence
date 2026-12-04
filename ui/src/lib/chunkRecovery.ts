import { createElement, lazy, type ComponentProps, type ComponentType } from "react";
import { composerField, sessionStore, stashDraft, type StorageLike } from "./draft";
import { buildChanged, parseBuild } from "./sse";

export const CHUNK_RELOAD_KEY = "cadence.chunkReload";
export const CHUNK_RELOAD_WINDOW_MS = 30_000;
export const UI_BUILD_CHECK_MIN_INTERVAL_MS = 5 * 60 * 1000;

const CHUNK_ERROR_PATTERNS = [
  /failed to fetch dynamically imported module/i,
  /error loading dynamically imported module/i,
  /importing a module script failed/i,
  /unable to preload css/i,
  /loading chunk [\w-]+ failed/i,
];

/** True when `error` looks like a failed lazy-route chunk or preload fetch. */
export function isChunkLoadError(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  const name = "name" in error && typeof error.name === "string" ? error.name : "";
  if (name === "ChunkLoadError") return true;
  const message = "message" in error && typeof error.message === "string" ? error.message : "";
  return CHUNK_ERROR_PATTERNS.some((pattern) => pattern.test(message));
}

export interface ChunkRecoveryOptions {
  storage?: StorageLike;
  now?: () => number;
  href?: string;
  stash?: () => void;
  reload?: () => void;
}

/**
 * Stash any active composer draft and reload once within `CHUNK_RELOAD_WINDOW_MS`.
 * Returns `false` when storage is unavailable or a reload already ran recently so
 * callers fall back to the route error boundary instead of looping.
 */
export function tryRecoverChunkError(opts: ChunkRecoveryOptions = {}): boolean {
  const storage = opts.storage ?? sessionStore();
  if (!storage) return false;

  const now = opts.now ? opts.now() : Date.now();
  try {
    const raw = storage.getItem(CHUNK_RELOAD_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { at?: unknown };
      if (
        typeof parsed?.at === "number" &&
        Number.isFinite(parsed.at) &&
        now - parsed.at >= 0 &&
        now - parsed.at < CHUNK_RELOAD_WINDOW_MS
      ) {
        return false;
      }
    }
  } catch {
    // Unparseable or blocked read — overwrite below if storage accepts writes.
  }

  const href =
    opts.href ??
    (typeof window !== "undefined" ? `${window.location.pathname}${window.location.search}` : "");
  try {
    storage.setItem(CHUNK_RELOAD_KEY, JSON.stringify({ at: now, href }));
  } catch {
    return false;
  }

  if (opts.stash) {
    opts.stash();
  } else if (typeof document !== "undefined") {
    stashDraft(storage, composerField(document)?.value);
  }

  if (opts.reload) {
    opts.reload();
  } else if (typeof window !== "undefined") {
    window.location.reload();
  }
  return true;
}

const failedLazyResetters = new Set<() => void>();

/** Reset failed `lazyRoute` wrappers before an explicit retry or navigation. */
export function resetFailedLazyRoutes(): void {
  for (const reset of failedLazyResetters) reset();
  failedLazyResetters.clear();
}

/** `React.lazy` wrapper that recovers once from stale-chunk dynamic import failures
 *  and resets on explicit retry or navigation so Retry re-invokes `loader()`. */
// oxlint-disable-next-line typescript/no-explicit-any -- matches React.lazy's own ComponentType<any> constraint
export function lazyRoute<T extends ComponentType<any>>(
  loader: () => Promise<{ default: T }>,
): ComponentType<ComponentProps<T>> {
  const makeLazy = () =>
    lazy<T>(() =>
      loader().then(
        (mod): { default: T } | Promise<{ default: T }> => {
          // vite:preloadError prevented the rejection because a reload is already in flight.
          if (!mod || typeof mod !== "object" || !("default" in mod)) {
            return new Promise<never>(() => {});
          }
          return mod;
        },
        (error: unknown): Promise<{ default: T }> => {
          if (isChunkLoadError(error) && tryRecoverChunkError()) {
            // Keep Suspense mounted until the browser completes the triggered reload.
            return new Promise<never>(() => {});
          }
          failedLazyResetters.add(reset);
          throw error;
        },
      ),
    );
  let Current = makeLazy();
  const reset = () => {
    Current = makeLazy();
  };
  return function LazyRoute(props: ComponentProps<T>) {
    return createElement(Current, props);
  };
}

/** Intercept Vite preload failures before they become unhandled rejections. */
export function installChunkPreloadRecovery(
  target: Pick<Window, "addEventListener" | "removeEventListener"> | undefined = typeof window !== "undefined"
    ? window
    : undefined,
  recover: () => boolean = () => tryRecoverChunkError(),
): () => void {
  if (!target) return () => {};
  const onPreloadError = (event: Event) => {
    // Only prevent Vite from rethrowing when reload recovery actually fires;
    // otherwise let the rejection reach lazyRoute -> RouteErrorBoundary.
    if (recover()) {
      event.preventDefault();
    }
  };
  target.addEventListener("vite:preloadError", onPreloadError);
  return () => target.removeEventListener("vite:preloadError", onPreloadError);
}

/** Read the currently served UI build stamp from `/assets/ui-build.json`. */
export async function fetchUiBuild(fetchImpl: typeof fetch = fetch): Promise<string | null> {
  try {
    const response = await fetchImpl("/assets/ui-build.json", {
      cache: "no-store",
      credentials: "same-origin",
    });
    if (!response.ok) return null;
    return parseBuild(await response.text());
  } catch {
    return null;
  }
}

export interface VisibilityDocument {
  readonly visibilityState: DocumentVisibilityState;
  addEventListener(type: string, listener: () => void): void;
  removeEventListener(type: string, listener: () => void): void;
}

export interface WatchUiBuildOptions {
  localBuild: string;
  onStale: (build: string) => void;
  fetchBuild?: () => Promise<string | null>;
  minIntervalMs?: number;
  now?: () => number;
  doc?: VisibilityDocument;
}

/**
 * Check `/assets/ui-build.json` lazily on tab focus (throttled) so UI-only
 * asset deploys surface the update notice even when the worker build stays fixed.
 */
export function watchUiBuild(opts: WatchUiBuildOptions): () => void {
  const doc = opts.doc ?? (typeof document !== "undefined" ? document : undefined);
  if (!doc) return () => {};

  const now = opts.now ?? (() => Date.now());
  const minIntervalMs = opts.minIntervalMs ?? UI_BUILD_CHECK_MIN_INTERVAL_MS;
  const loadBuild = opts.fetchBuild ?? (() => fetchUiBuild());
  let lastCheckedAt = now();
  let disposed = false;

  const onVisibilityChange = () => {
    if (disposed || doc.visibilityState !== "visible") return;
    const current = now();
    if (current - lastCheckedAt < minIntervalMs) return;
    lastCheckedAt = current;
    void loadBuild().then((serverBuild) => {
      if (disposed || !serverBuild) return;
      if (buildChanged(serverBuild, opts.localBuild)) {
        opts.onStale(serverBuild);
      }
    });
  };

  doc.addEventListener("visibilitychange", onVisibilityChange);
  return () => {
    disposed = true;
    doc.removeEventListener("visibilitychange", onVisibilityChange);
  };
}
