/**
 * Generic stores for caller-owned resource fetches.
 *
 * Every screen reads the same shape, so "loading", "failed" and "empty"
 * mean the same thing everywhere:
 *
 * - `loading` — nothing has loaded yet and a request is in flight (a
 *   retry after a failure is a load again, not a failure).
 * - `ok` / `empty` — the last request succeeded; `empty` when the payload
 *   has no rows.
 * - `stale` — a refresh failed after an earlier success. The last good
 *   payload stays in `data`; `error` says why the refresh failed.
 * - `failed` — the request failed and nothing has ever loaded.
 *
 * Requests coalesce per resource: `refresh()` while one is in flight joins
 * it, and `invalidate()` (a change notification) while one is in flight
 * schedules exactly one trailing request, because the in-flight one may
 * have been answered from before the change.
 *
 * Stale-while-revalidate: `revalidate()` is what a screen calls when it
 * comes on screen. Loaded data stays visible while the refetch runs, and
 * data younger than `freshMs` is not refetched at all — so returning to a
 * slow screen (`/api/overview` takes seconds) paints at once.
 *
 * Local writes win over older fetches: `write` and `mutate` bump the
 * store's generation, and a request started before the bump is dropped
 * when it lands (with one trailing request queued) — so a drawer save or
 * a stream frame is never reverted by a fetch that predates it.
 *
 * `QueryCache` keys the stores: `cache.resource(key, fetcher)` hands every
 * caller of one key the same store, so two components asking for the same
 * key share one request and one state.
 *
 * No React here — `useResource` adapts a store to a component — so the
 * state machine is unit-tested in plain node (see tests/cache.test.ts).
 */

export type ResourceStatus = "loading" | "ok" | "stale" | "failed" | "empty";

export interface ResourceState<T> {
  data: T | null;
  status: ResourceStatus;
  /** The last request's failure, kept while `stale` or `failed`. */
  error: string | null;
  /** A failed read triggered the configured retirement policy; only a fresh success/reset clears it. */
  discarded?: boolean;
  /** Epoch ms of the last successful load. */
  asOf: number | null;
  /** A request is in flight (also true behind `ok`/`stale` rows). */
  inFlight: boolean;
}

export interface ResourceOptions<T> {
  /** A successful payload with nothing to show — status `empty`. */
  isEmpty?: (data: T) => boolean;
  /** How long a successful load counts as fresh for `revalidate()`. */
  freshMs?: number;
  /** Protected resources can discard observations on an access refusal. */
  discardOnError?: (error: unknown) => boolean;
  /** Protected lists may not retain cards when nobody observes them. */
  discardWhenUnused?: boolean;
  /** Retire related observations only after a current read triggers discardOnError. */
  onDiscard?: () => void;
  now?: () => number;
}

function message(e: unknown): string {
  if (e && typeof e === "object" && "message" in e) {
    const detail = e.message;
    if (typeof detail === "string" && detail !== "") return detail;
    // A server refusal can carry its reason one level down, as
    // `{ error: { code, message } }`. Reach it rather than stringifying
    // the object — "[object Object]" says nothing about what refused.
    if (detail !== null && typeof detail === "object" && "message" in detail) {
      const nested = detail.message;
      if (typeof nested === "string" && nested !== "") return nested;
    }
    return "request failed";
  }
  return String(e);
}

export class Resource<T> {
  private state: ResourceState<T> = {
    data: null,
    status: "loading",
    error: null,
    asOf: null,
    inFlight: false,
  };
  private inflight: Promise<void> | null = null;
  private trailing = false;
  /** Bumped by every local write; a fetch from an older one is dropped. */
  private generation = 0;
  /** Access-boundary epoch: old requests cannot repopulate a paused/reset store. */
  private epoch = 0;
  /** Invalidated while nobody watched: the next `revalidate` fetches. */
  private invalid = false;
  /** Server answered 501 Not Implemented: do not retry via invalidate/revalidate. */
  private notImplemented = false;
  private readonly listeners = new Set<() => void>();
  private watchers?: Set<(changedId?: string) => void>;
  private observation = 0;
  /** Dependent reads need not restart when an older successful fetch finishes. */
  observationVersion = (): number => this.observation;
  /** Only a subscribed live feed can keep a borrowed snapshot current. */
  streamConnected = false;
  private batching = false;
  get batchPending(): boolean { return this.batching; }

  /** Hide dependent results immediately, but wait for the coalesced refresh. */
  setBatchPending(pending: boolean): void {
    if (this.batching === pending) return;
    this.batching = pending;
    if (this.observed() || this.watchers?.size) this.set({});
  }
  private readonly fetcher: () => Promise<T>;
  private readonly isEmpty: (data: T) => boolean;
  private readonly freshMs: number;
  private readonly discardOnError: (error: unknown) => boolean;
  private readonly discardWhenUnused: boolean;
  private readonly onDiscard: (() => void) | undefined;
  private readonly now: () => number;

  constructor(fetcher: () => Promise<T>, opts: ResourceOptions<T> = {}, private readonly readsAllowed: () => boolean = () => true) {
    this.fetcher = fetcher;
    this.isEmpty = opts.isEmpty ?? (() => false);
    this.freshMs = opts.freshMs ?? 0;
    this.discardOnError = opts.discardOnError ?? (() => false);
    this.discardWhenUnused = opts.discardWhenUnused ?? false;
    this.onDiscard = opts.onDiscard;
    this.now = opts.now ?? Date.now;
  }

  /** Current snapshot. The object is replaced on every change. */
  get = (): ResourceState<T> => this.state;

  /** Imperative actions must not act on an invalidated or superseded answer. */
  settledData(includeEmpty = false): T | null {
    if (this.invalid || this.state.inFlight || this.state.error !== null) return null;
    return this.state.status === "ok" || (includeEmpty && this.state.status === "empty") ? this.state.data : null;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      if (this.listeners.delete(listener) && this.discardWhenUnused && !this.observed()) this.reset();
    };
  };

  /** Follow changes without causing fetches or keeping an unused payload alive. */
  watch = (listener: (changedId?: string) => void): (() => void) => {
    const watchers = this.watchers ??= new Set();
    watchers.add(listener);
    return () => { watchers.delete(listener); };
  };

  /** A dependent read can change even if the current payload doesn't contain the affected row. */
  notifyWatchers(changedId?: string): void {
    if (this.watchers?.size) this.set({}, false, changedId);
  }

  /** An overlapping, newer read won. The pending snapshot is already
   * ineligible; keep it so on settlement without interrupting that reader. */
  invalidatePendingSnapshot(): void {
    if (this.state.inFlight) this.invalid = true;
  }

  /** Whether any component is subscribed. */
  observed = (): boolean => this.listeners.size > 0;

  /** Fetch now, or join the request already in flight. */
  refresh = (): Promise<void> => this.refreshUsing(this.fetcher);

  /**
   * An explicit request variant, through the same state/error lifecycle.
   * The fetcher applies only to this run; revalidation and trailing loads
   * keep the default fetcher. Joins any request already in flight.
   */
  refreshUsing = (fetcher: () => Promise<T>): Promise<void> => {
    if (!this.readsAllowed()) return Promise.resolve();
    if (this.inflight) return this.inflight;
    this.invalid = false;
    const started = this.generation;
    const epoch = this.epoch;
    this.set({
      inFlight: true,
      // With nothing loaded a retry is a load, not a standing failure.
      status: this.state.data === null ? "loading" : this.state.status,
    });
    const run = fetcher().then(
      (data) => {
        if (epoch !== this.epoch) return;
        this.notImplemented = false;
        if (this.generation !== started) {
          // A local write landed while this was in flight: its data is
          // newer than this answer. Drop it and ask again.
          this.trailing = true;
          return;
        }
        this.set({
          data,
          status: this.isEmpty(data) ? "empty" : "ok",
          error: null,
          discarded: false,
          asOf: this.now(),
        }, this.invalid);
      },
      (e: unknown) => {
        if (epoch !== this.epoch) return;
        // A local write since the request started is fresher than any
        // failure of it.
        if (this.generation !== started) return;
        this.notImplemented = typeof e === "object" && e !== null && "status" in e && e.status === 501;
        const discard = this.discardOnError(e);
        this.set({
          data: discard ? null : this.state.data,
          asOf: discard ? null : this.state.asOf,
          status: discard || this.state.data === null ? "failed" : "stale",
          error: message(e),
          discarded: discard || this.state.discarded === true,
        });
        if (discard) this.onDiscard?.();
      },
    );
    this.inflight = run.finally(() => {
      if (epoch !== this.epoch) return;
      this.inflight = null;
      if (this.trailing) {
        this.trailing = false;
        // Any number of invalidations during flight → one more request.
        void this.refresh();
      } else {
        this.set({ inFlight: false }, this.invalid && this.state.error === null);
      }
    });
    return this.inflight;
  };

  /**
   * The data changed on the server but nobody is looking: fetch on the
   * next `revalidate` (when a screen shows it) instead of now.
   */
  markInvalid = (): void => {
    if (this.discardWhenUnused && !this.observed() && (this.inflight || this.state.data !== null)) {
      this.reset();
      return;
    }
    this.invalid = true;
    // Subscribers that derive eligibility from settledData need a new
    // snapshot even when no passive watcher is mounted.
    if (this.observed() || this.watchers?.size) this.set({});
  };

  /**
   * The data changed on the server. Fetch now; if a request is already in
   * flight it may predate the change, so queue one trailing request
   * (never more than one).
   */
  invalidate = (): Promise<void> => {
    if (this.notImplemented) return Promise.resolve();
    if (this.inflight) {
      this.trailing = true;
      this.notifyWatchers();
      return this.inflight;
    }
    return this.refresh();
  };

  /**
   * Stale-while-revalidate: fetch unless the last success is younger than
   * `freshMs`. Joins a request in flight; never blanks loaded data.
   */
  revalidate = (): Promise<void> => {
    if (this.notImplemented) return Promise.resolve();
    if (this.inflight) return this.inflight;
    const { asOf } = this.state;
    if (
      !this.invalid &&
      asOf !== null &&
      this.state.status !== "stale" &&
      this.now() - asOf < this.freshMs
    ) {
      return Promise.resolve();
    }
    return this.refresh();
  };

  /**
   * Replace the data from outside a fetch — a stream frame or a write
   * response that carries the whole value. Unlike `mutate` it also works
   * before the first load, and it counts as a fresh success.
   */
  write = (fn: (data: T | null) => T): void => {
    const data = fn(this.state.data);
    this.generation += 1;
    this.set({
      data,
      status: this.isEmpty(data) ? "empty" : "ok",
      error: null,
      discarded: false,
      asOf: this.now(),
    });
  };

  /**
   * Apply an authoritative local change (a write response) to loaded data.
   * A no-op before the first load — the next fetch brings it.
   */
  mutate = (fn: (data: T) => T): void => {
    if (this.state.data === null) return;
    const data = fn(this.state.data);
    this.generation += 1;
    // Loaded data means ok, empty or stale; a write does not clear stale.
    const status = this.isEmpty(data)
      ? "empty"
      : this.state.status === "stale"
        ? "stale"
        : "ok";
    this.set({ data, status });
  };

  /** Stop trailing work without throwing away same-session observations. */
  pause = (): void => {
    this.epoch += 1;
    this.inflight = null;
    this.trailing = false;
    this.invalid = true;
    this.set({ inFlight: false });
  };

  /** Clear private observations while keeping shared resource handles valid. */
  reset = (): void => {
    this.pause();
    this.notImplemented = false;
    this.generation += 1;
    this.set({ data: null, status: "loading", error: null, discarded: false, asOf: null, inFlight: false });
  };

  private set(patch: Partial<ResourceState<T>>, superseded = false, changedId?: string): void {
    if (!superseded) this.observation++;
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) listener();
    if (this.watchers) for (const listener of this.watchers) listener(changedId);
  }
}

/**
 * Keyed stores: one `Resource` per key, created on first use and shared by
 * every later caller. The fetcher and options of the first call win — a key
 * names one server resource, so later callers would pass the same ones.
 */
export class QueryCache {
  protected readonly entries = new Map<string, Resource<unknown>>();
  /** Family keys — per-argument stores that may be evicted when idle. */
  private readonly evictable = new Set<string>();
  private readonly maxIdle: number;

  /** `maxIdle`: family stores kept while nobody subscribes (oldest go first). */
  constructor(opts: { maxIdle?: number } = {}) {
    this.maxIdle = opts.maxIdle ?? 32;
  }

  protected createResource<T>(fetcher: () => Promise<T>, opts?: ResourceOptions<T>): Resource<T> {
    return new Resource(fetcher, opts);
  }

  resource<T>(key: string, fetcher: () => Promise<T>, opts?: ResourceOptions<T>): Resource<T> {
    let entry = this.entries.get(key) as Resource<T> | undefined;
    if (!entry) {
      entry = this.createResource(fetcher, opts);
    }
    // Map order is recency order: re-insert on every use.
    this.entries.delete(key);
    this.entries.set(key, entry as Resource<unknown>);
    return entry;
  }

  /** A family of keys under one prefix: `family("issue", api.issue)("CAD-1")`. */
  family<A extends string, T>(
    prefix: string,
    fetcher: (arg: A) => Promise<T>,
    opts?: ResourceOptions<T> | ((arg: A) => ResourceOptions<T>),
  ): (arg: A) => Resource<T> {
    return (arg) => {
      const key = `${prefix}:${arg}`;
      const entry = this.resource(key, () => fetcher(arg), typeof opts === "function" ? opts(arg) : opts);
      this.evictable.add(key);
      this.evict();
      return entry;
    };
  }

  /** The store for `key` if anything created it, else null. */
  peek<T>(key: string): Resource<T> | null {
    return (this.entries.get(key) as Resource<T> | undefined) ?? null;
  }

  /** Visit the existing store and family members without creating any stores. */
  forEachResource<T>(key: string, visit: (resource: Resource<T>, arg: string | null) => void): void {
    const prefix = `${key}:`;
    for (const [k, entry] of this.entries) {
      if (k === key) visit(entry as Resource<T>, null);
      else if (k.startsWith(prefix)) visit(entry as Resource<T>, k.slice(prefix.length));
    }
  }

  /**
   * The data behind `key` (or every `key:…` family member) changed. Stores
   * a component is subscribed to refetch now; the others are only marked,
   * and refetch when a screen revalidates them — so invalidating a family
   * costs one request per store on screen, not one per id ever loaded.
   */
  invalidate(key: string): void {
    this.forEachResource(key, (entry) => {
      if (entry.observed()) void entry.invalidate();
      else entry.markInvalid();
    });
  }

  /** Drop the least recently used idle family stores beyond `maxIdle`. */
  private evict(): void {
    const idle = [...this.evictable].filter((k) => {
      const entry = this.entries.get(k);
      return entry && !entry.observed() && !entry.get().inFlight;
    });
    // `idle` follows Set insertion order; order it by recency instead.
    const order = [...this.entries.keys()];
    idle.sort((a, b) => order.indexOf(a) - order.indexOf(b));
    for (const k of idle.slice(0, Math.max(0, idle.length - this.maxIdle))) {
      this.entries.delete(k);
      this.evictable.delete(k);
    }
  }
}
