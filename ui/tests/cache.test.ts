import { invalidatedBy, Resource, RESOURCE_NAMES } from "../src/lib/cache";

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
}

/** A fetcher whose calls the test answers one at a time. */
function scripted<T>() {
  const pending: { resolve: (v: T) => void; reject: (e: unknown) => void }[] = [];
  let calls = 0;
  const fetcher = () => {
    calls += 1;
    return new Promise<T>((resolve, reject) => pending.push({ resolve, reject }));
  };
  return {
    fetcher,
    calls: () => calls,
    resolve: (v: T) => pending.shift()!.resolve(v),
    reject: (e: unknown) => pending.shift()!.reject(e),
  };
}

const flush = () => new Promise<void>((r) => setTimeout(r, 0));

async function main() {
  // loading → ok, with asOf stamped from the clock.
  {
    const s = scripted<number[]>();
    const r = new Resource(s.fetcher, { isEmpty: (d) => d.length === 0, now: () => 42 });
    equal(r.get().status, "loading", "initial status");
    const p = r.refresh();
    equal(r.get().status, "loading", "first request in flight");
    equal(r.get().inFlight, true, "in flight flag");
    s.resolve([1]);
    await p;
    await flush();
    equal(r.get().status, "ok", "loaded");
    equal(r.get().data, [1], "loaded data");
    equal(r.get().asOf, 42, "asOf");
    equal(r.get().inFlight, false, "settled");
  }

  // A successful empty payload is `empty`, not `failed` and not `loading`.
  {
    const s = scripted<number[]>();
    const r = new Resource(s.fetcher, { isEmpty: (d) => d.length === 0 });
    const p = r.refresh();
    s.resolve([]);
    await p;
    equal(r.get().status, "empty", "empty payload");
    equal(r.get().error, null, "empty has no error");
  }

  // ok → stale on a failed refresh: the last good payload stays.
  {
    const s = scripted<number[]>();
    const r = new Resource(s.fetcher, { now: () => 7 });
    let p = r.refresh();
    s.resolve([1, 2]);
    await p;
    p = r.refresh();
    equal(r.get().status, "ok", "refresh over data keeps ok while in flight");
    equal(r.get().data, [1, 2], "data kept while in flight");
    s.reject(new Error("503 overview timeout"));
    await p;
    equal(r.get().status, "stale", "failed refresh over data");
    equal(r.get().data, [1, 2], "stale keeps last good payload");
    equal(r.get().error, "503 overview timeout", "stale names the failure");
    equal(r.get().asOf, 7, "asOf is the last success");
    // The next success clears stale.
    p = r.refresh();
    s.resolve([3]);
    await p;
    equal(r.get().status, "ok", "recovered");
    equal(r.get().error, null, "recovered clears error");
  }

  // failed only when nothing ever loaded; a retry is a load again.
  {
    const s = scripted<number[]>();
    const r = new Resource(s.fetcher);
    let p = r.refresh();
    s.reject(new Error("connection refused"));
    await p;
    equal(r.get().status, "failed", "no data + failure");
    equal(r.get().data, null, "failed has no data");
    p = r.refresh();
    equal(r.get().status, "loading", "retry after failure is loading, not failed");
    s.resolve([9]);
    await p;
    equal(r.get().status, "ok", "retry succeeded");
  }

  // Coalescing: a second refresh while one is in flight joins it.
  {
    const s = scripted<number[]>();
    const r = new Resource(s.fetcher);
    const a = r.refresh();
    const b = r.refresh();
    const c = r.refresh();
    equal(s.calls(), 1, "concurrent refreshes share one request");
    equal(a === b && b === c, true, "joined callers share one promise");
    s.resolve([1]);
    await a;
    await flush();
    equal(s.calls(), 1, "no extra request after a joined refresh");
    equal(r.get().inFlight, false, "settled after join");
  }

  // Invalidations during flight coalesce into exactly one trailing request
  // (the in-flight answer may predate the change).
  {
    const s = scripted<number[]>();
    const r = new Resource(s.fetcher);
    const first = r.invalidate();
    void r.invalidate();
    void r.invalidate();
    void r.invalidate();
    equal(s.calls(), 1, "invalidations during flight do not stack requests");
    s.resolve([1]);
    await first;
    await flush();
    equal(s.calls(), 2, "one trailing request for many invalidations");
    equal(r.get().inFlight, true, "trailing request in flight");
    s.resolve([2]);
    await flush();
    await flush();
    equal(r.get().data, [2], "trailing request's answer wins");
    equal(r.get().inFlight, false, "settled after trailing");
    equal(s.calls(), 2, "nothing further queued");
  }

  // Losing the last reader retires a protected catalog and its pending read.
  {
    const s = scripted<string[]>();
    const r = new Resource(s.fetcher, { discardWhenUnused: true });
    const offBoard = r.subscribe(() => {});
    const offSearch = r.subscribe(() => {});
    r.write(() => ["visible while authorized"]);
    const older = r.refresh();
    offBoard();
    equal(r.get().data, ["visible while authorized"], "the catalog stays visible to the remaining reader");
    offSearch();
    s.resolve(["answer started while the catalog was open"]);
    await older;
    equal(r.get().data, null, "closed catalog cannot show a pre-close snapshot");
    const waiting = r.refresh();
    r.markInvalid();
    s.resolve(["answer started before idle invalidation"]);
    await waiting;
    equal(r.get().data, null, "idle access invalidation also fences pending reads");
  }

  // mutate applies an authoritative write to loaded data only.
  {
    const s = scripted<number[]>();
    const r = new Resource(s.fetcher, { isEmpty: (d) => d.length === 0 });
    r.mutate((d) => [...d, 1]);
    equal(r.get().data, null, "mutate before first load is a no-op");
    const p = r.refresh();
    s.resolve([]);
    await p;
    equal(r.get().status, "empty", "empty before write");
    r.mutate((d) => [...d, 5]);
    equal(r.get().status, "ok", "a created row leaves empty");
    equal(r.get().data, [5], "mutated data");
  }

  // Subscribers hear every transition; unsubscribe stops it.
  {
    const s = scripted<number>();
    const r = new Resource(s.fetcher);
    const seen: string[] = [];
    const off = r.subscribe(() => seen.push(r.get().status));
    const p = r.refresh();
    s.resolve(1);
    await p;
    off();
    void r.refresh();
    equal(seen.includes("ok"), true, "listener saw ok");
    const n = seen.length;
    await flush();
    equal(seen.length, n, "unsubscribed listener hears nothing");
  }

  // Explicit variants share failure/coalescing rules without changing later loads.
  {
    const normal = scripted<number>();
    const fresh = scripted<number>();
    const r = new Resource(normal.fetcher, { freshMs: 60000 });
    r.write(() => 1);
    const first = r.refreshUsing(fresh.fetcher);
    const joined = r.refreshUsing(fresh.fetcher);
    equal(fresh.calls(), 1, "explicit variants coalesce");
    fresh.reject(new Error("variant unavailable"));
    await Promise.all([first, joined]);
    equal(r.get().data, 1, "failed variant retains observation");
    equal(r.get().status, "stale", "failed variant marks shared data stale");
    const retry = r.revalidate();
    equal(normal.calls(), 1, "stale revalidation uses default fetcher");
    normal.resolve(2);
    await retry;
    equal(r.get().data, 2, "default revalidation replaces stale observation");
    equal(r.get().error, null, "successful revalidation clears variant error");
    const older = r.refreshUsing(fresh.fetcher);
    r.write(() => 3);
    fresh.resolve(4);
    await older;
    equal(r.get().data, 3, "newer writes win over explicit variant response");
    equal(normal.calls(), 2, "generation conflict trails with default fetcher");
    normal.resolve(5);
    await r.refresh();
    equal(r.get().data, 5, "trailing default observation settles");
  }

  // Protected observations are retained for availability errors, purged on refusal.
  {
    const s = scripted<number>();
    const r = new Resource(s.fetcher, { discardOnError: (e) => e instanceof Error && e.message === "forbidden" });
    r.write(() => 1);
    const availability = r.refresh(); s.reject(new Error("unavailable")); await availability;
    equal(r.get().data, 1, "ordinary availability error retains protected observation");
    const refused = r.refresh(); s.reject(new Error("forbidden")); await refused;
    equal(r.get().data, null, "refusal purges protected observation");
    equal(r.get().asOf, null, "refusal clears success freshness");
    equal(r.get().discarded, true, "consumers can distinguish denied private data from transport failure");
    const unavailable = r.revalidate(); s.reject(new Error("unavailable")); await unavailable;
    equal(r.get().data, null, "later availability error cannot resurrect purged observation");
    equal(r.get().status, "failed", "purged observation remains a failed load");
    equal(r.get().discarded, true, "transport failure cannot erase a prior private-data retirement");
    const admitted = r.revalidate(); s.resolve(2); await admitted;
    equal(r.get().data, 2, "admitted read restores a protected observation");
    equal(r.get().discarded, false, "fresh admitted read clears the retirement notice");
    const old = r.refresh(); r.write(() => 3); s.reject(new Error("forbidden")); await old;
    equal(r.get().data, 3, "older refusal cannot purge newer authoritative write");
  }

  // Stream frames: the server names resources; `{}` means refetch all.
  equal(
    invalidatedBy('{"resources":["agents","issue","overview"]}'),
    ["agents", "issue", "overview"],
    "named resources",
  );
  equal(invalidatedBy('{"resources":["monitors","overview"]}'), ["overview"], "unknown names dropped");
  equal(invalidatedBy("{}"), [...RESOURCE_NAMES], "old server frame refetches all");
  equal(invalidatedBy("not json"), [...RESOURCE_NAMES], "bad frame refetches all");
  equal(invalidatedBy(undefined), [...RESOURCE_NAMES], "missing data refetches all");
  equal(invalidatedBy('{"resources":[]}'), [], "explicit empty list refetches nothing");
  equal(invalidatedBy('{"resources":["threads"]}'), ["threads"], "threads frame is kept");

  console.log("resource checks passed");
}

// An uncaught throw exits node non-zero, failing the script.
main().catch((e) => {
  setTimeout(() => {
    throw e;
  });
});
