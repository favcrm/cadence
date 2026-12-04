/**
 * CAD-3026: unit and DOM coverage for stale chunk reload recovery,
 * vite:preloadError handling, RouteErrorBoundary fallback/reset,
 * throttled ui-build.json drift detection, and clean hard-nav upgrades.
 */
declare function require(name: string): any;
export {};

function ok(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

function equal(actual: unknown, expected: unknown, msg: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${msg}: expected ${e}, got ${a}`);
}

const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function makeStorage(fails = false) {
  const map = new Map<string, string>();
  const run = <T,>(fn: () => T): T => {
    if (fails) throw new Error("storage denied");
    return fn();
  };
  return {
    map,
    getItem: (k: string) => run(() => map.get(k) ?? null),
    setItem: (k: string, v: string) => run(() => void map.set(k, v)),
    removeItem: (k: string) => run(() => void map.delete(k)),
  };
}

async function main() {
  const {
    CHUNK_RELOAD_WINDOW_MS,
    UI_BUILD_CHECK_MIN_INTERVAL_MS,
    installChunkPreloadRecovery,
    isChunkLoadError,
    tryRecoverChunkError,
    watchUiBuild,
  } = require("../src/lib/chunkRecovery") as typeof import("../src/lib/chunkRecovery");
  const { takeDraft } = require("../src/lib/draft") as typeof import("../src/lib/draft");

  // ---- 1. isChunkLoadError detection ----
  equal(
    isChunkLoadError(new TypeError("Failed to fetch dynamically imported module: https://x/assets/Wiki-4c938f21.js")),
    true,
    "Chrome/Vite dynamic import error",
  );
  equal(
    isChunkLoadError(new Error("error loading dynamically imported module: /assets/Wiki.js")),
    true,
    "Firefox dynamic import error",
  );
  equal(
    isChunkLoadError(new TypeError("Importing a module script failed.")),
    true,
    "Safari dynamic import error",
  );
  equal(
    isChunkLoadError(new Error("Unable to preload CSS for /assets/index.css")),
    true,
    "Vite CSS preload error",
  );
  equal(
    isChunkLoadError(Object.assign(new Error("boom"), { name: "ChunkLoadError" })),
    true,
    "named ChunkLoadError",
  );
  equal(isChunkLoadError(new Error("Cannot read properties of null")), false, "regular runtime error");
  equal(isChunkLoadError("string error"), false, "non-object error");

  // ---- 2. tryRecoverChunkError loop guard + draft stash ----
  {
    const store = makeStorage();
    let now = 100_000;
    let reloads = 0;
    let draftStashed = false;

    const first = tryRecoverChunkError({
      storage: store,
      now: () => now,
      href: "/wiki/global/README.md",
      stash: () => {
        draftStashed = true;
        store.setItem("cadence.reload.composerDraft", "unsent reply");
      },
      reload: () => {
        reloads += 1;
      },
    });
    equal(first, true, "first chunk failure triggers reload");
    equal(reloads, 1, "reload called once");
    equal(draftStashed, true, "draft stashed before reload");
    equal(takeDraft(store), "unsent reply", "stashed draft survives");

    now += 5_000;
    const second = tryRecoverChunkError({
      storage: store,
      now: () => now,
      href: "/wiki/global/README.md",
      reload: () => {
        reloads += 1;
      },
    });
    equal(second, false, "second failure inside 30s window does not reload-loop");
    equal(reloads, 1, "reload count unchanged inside loop-guard window");

    now += CHUNK_RELOAD_WINDOW_MS;
    const afterWindow = tryRecoverChunkError({
      storage: store,
      now: () => now,
      href: "/wiki/global/README.md",
      reload: () => {
        reloads += 1;
      },
    });
    equal(afterWindow, true, "reload allowed again after window expires");
    equal(reloads, 2, "reload count increments after window");

    const denied = makeStorage(true);
    const blocked = tryRecoverChunkError({
      storage: denied,
      now: () => now,
      reload: () => {
        reloads += 1;
      },
    });
    equal(blocked, false, "refuses auto-reload when storage is unavailable");
    equal(reloads, 2, "no reload on blocked storage");
  }

  // ---- 3. vite:preloadError interception ----
  {
    const listeners = new Map<string, Set<(event: Event) => void>>();
    const target = {
      addEventListener: (type: string, fn: (event: Event) => void) => {
        const set = listeners.get(type) ?? new Set();
        set.add(fn);
        listeners.set(type, set);
      },
      removeEventListener: (type: string, fn: (event: Event) => void) => {
        listeners.get(type)?.delete(fn);
      },
    };
    let recovered = 0;
    let shouldRecover = true;
    const dispose = installChunkPreloadRecovery(target as unknown as Window, () => {
      if (!shouldRecover) return false;
      recovered += 1;
      return true;
    });
    let prevented = false;
    const fakeEvent = { preventDefault: () => { prevented = true; } } as unknown as Event;
    for (const fn of listeners.get("vite:preloadError") ?? []) fn(fakeEvent);
    equal(prevented, true, "preloadError calls preventDefault when recovery fires");
    equal(recovered, 1, "preloadError invokes recovery");

    shouldRecover = false;
    let preventedWhenGuarded = false;
    const guardedEvent = { preventDefault: () => { preventedWhenGuarded = true; } } as unknown as Event;
    for (const fn of listeners.get("vite:preloadError") ?? []) fn(guardedEvent);
    equal(preventedWhenGuarded, false, "preloadError leaves default unprevented when loop-guarded");

    dispose();
    equal(listeners.get("vite:preloadError")?.size ?? 0, 0, "cleanup removes listener");
  }

  // ---- 4. watchUiBuild throttled visibility drift detection ----
  {
    let now = 1_000_000;
    let fetches = 0;
    let answer: string | null = "0.1.0+buildB";
    const staleSeen: string[] = [];
    const visListeners = new Set<() => void>();
    const doc = {
      visibilityState: "visible" as DocumentVisibilityState,
      addEventListener: (type: string, fn: () => void) => {
        if (type === "visibilitychange") visListeners.add(fn);
      },
      removeEventListener: (type: string, fn: () => void) => {
        if (type === "visibilitychange") visListeners.delete(fn);
      },
    };
    const stop = watchUiBuild({
      localBuild: "0.1.0+buildA",
      onStale: (build) => staleSeen.push(build),
      fetchBuild: async () => {
        fetches += 1;
        return answer;
      },
      now: () => now,
      doc,
    });
    equal(fetches, 0, "does not fetch eagerly at boot");
    for (const fn of visListeners) fn();
    await flush();
    equal(fetches, 0, "throttles checks inside min interval");

    now += UI_BUILD_CHECK_MIN_INTERVAL_MS;
    doc.visibilityState = "hidden";
    for (const fn of visListeners) fn();
    await flush();
    equal(fetches, 0, "ignores hidden visibility transitions");

    doc.visibilityState = "visible";
    answer = "0.1.0+buildA";
    for (const fn of visListeners) fn();
    await flush();
    equal(fetches, 1, "fetches once visible past interval");
    equal(staleSeen, [], "matching build does not mark stale");

    now += UI_BUILD_CHECK_MIN_INTERVAL_MS;
    answer = "unknown";
    for (const fn of visListeners) fn();
    await flush();
    equal(staleSeen, [], "unknown build does not mark stale");

    now += UI_BUILD_CHECK_MIN_INTERVAL_MS;
    answer = "0.1.0+buildB";
    for (const fn of visListeners) fn();
    await flush();
    equal(staleSeen, ["0.1.0+buildB"], "new UI build triggers onStale");
    stop();
  }

  // ---- 5. RouteErrorBoundary fallback, resetKey reset, and hard-nav predicate ----
  {
    const { Window } = require("happy-dom");
    const win = new Window({ url: "http://localhost/projects" });
    for (const name of [
      "window", "document", "Node", "Element", "HTMLElement", "HTMLTextAreaElement",
      "HTMLButtonElement", "SVGElement", "navigator", "Event", "MouseEvent", "location", "history",
    ]) {
      Object.defineProperty(globalThis, name, {
        value: name === "window" ? win : win[name],
        configurable: true,
        writable: true,
      });
    }
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

    const React = require("react") as typeof import("react");
    const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
    const { act } = React;
    const RouteErrorBoundary = (require("../src/ui/RouteErrorBoundary") as typeof import("../src/ui/RouteErrorBoundary")).default;
    const { navigate, setHardNavPredicate } = require("../src/lib/useLocation") as typeof import("../src/lib/useLocation");

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    let shouldThrow = true;
    function ProblemView() {
      if (shouldThrow) {
        throw new TypeError("Failed to fetch dynamically imported module: https://x/assets/Wiki-4c938f21.js");
      }
      return React.createElement("div", { "data-ok": "1" }, "loaded ok");
    }

    let reloadClicks = 0;
    const origError = console.error;
    console.error = () => {};
    try {
      await act(async () => {
        root.render(
          React.createElement(
            RouteErrorBoundary,
            { resetKey: "/wiki", onReload: () => { reloadClicks += 1; } },
            React.createElement(ProblemView),
          ),
        );
      });
      ok(host.textContent?.includes("Couldn’t load this view"), "renders chunk recovery title");
      const buttons = [...host.querySelectorAll("button")];
      const reloadBtn = buttons.find((b) => b.textContent?.includes("Reload"));
      const retryBtn = buttons.find((b) => b.textContent?.includes("Retry"));
      ok(reloadBtn, "Reload button present");
      ok(retryBtn, "Retry button present");

      await act(async () => {
        reloadBtn.click();
      });
      equal(reloadClicks, 1, "Reload button invokes onReload");

      shouldThrow = false;
      await act(async () => {
        retryBtn.click();
      });
      ok(host.querySelector("[data-ok='1']"), "Retry clears boundary error and mounts route");

      shouldThrow = true;
      await act(async () => {
        root.render(
          React.createElement(
            RouteErrorBoundary,
            { resetKey: "/wiki", onReload: () => { reloadClicks += 1; } },
            React.createElement(ProblemView),
          ),
        );
      });
      ok(host.textContent?.includes("Couldn’t load this view"), "boundary catches subsequent failure");

      shouldThrow = false;
      await act(async () => {
        root.render(
          React.createElement(
            RouteErrorBoundary,
            { resetKey: "/agents", onReload: () => { reloadClicks += 1; } },
            React.createElement(ProblemView),
          ),
        );
      });
      ok(host.querySelector("[data-ok='1']"), "changing resetKey clears error automatically");

      // Hard-nav predicate upgrades cleanly on pathname change only when composer is clean.
      const assigned: string[] = [];
      const origLocation = window.location;
      const fakeLoc = {
        pathname: "/projects",
        search: "",
        href: "http://localhost/projects",
        origin: "http://localhost",
        assign: (url: string) => assigned.push(url),
      };
      Object.defineProperty(globalThis, "location", { value: fakeLoc, configurable: true, writable: true });
      Object.defineProperty(window, "location", { value: fakeLoc, configurable: true, writable: true });

      setHardNavPredicate(() => true);
      const wrap = document.createElement("div");
      wrap.setAttribute("data-composer", "");
      const ta = document.createElement("textarea");
      ta.value = "unsent draft";
      wrap.appendChild(ta);
      document.body.appendChild(wrap);

      navigate("/wiki");
      equal(assigned, [], "dirty composer keeps navigation inside SPA");

      ta.value = "   ";
      navigate("/wiki?page=README");
      equal(assigned, ["http://localhost/wiki?page=README"], "clean composer upgrades via full document load");

      setHardNavPredicate(null);
      Object.defineProperty(globalThis, "location", { value: origLocation, configurable: true, writable: true });
      Object.defineProperty(window, "location", { value: origLocation, configurable: true, writable: true });

      // lazyRoute resets its inner React.lazy on chunk failure so Retry re-invokes loader().
      const { lazyRoute, CHUNK_RELOAD_KEY } = require("../src/lib/chunkRecovery") as typeof import("../src/lib/chunkRecovery");
      const sessStore = makeStorage();
      sessStore.setItem(CHUNK_RELOAD_KEY, JSON.stringify({ at: Date.now(), href: "/wiki" }));
      Object.defineProperty(win, "sessionStorage", { value: sessStore, configurable: true, writable: true });
      Object.defineProperty(globalThis, "sessionStorage", { value: sessStore, configurable: true, writable: true });

      let attempts = 0;
      let failLazy = true;
      const LazyView = lazyRoute(async () => {
        attempts += 1;
        if (failLazy) {
          throw new TypeError("Failed to fetch dynamically imported module: https://x/assets/Wiki-4c938f21.js");
        }
        return { default: () => React.createElement("div", { "data-lazy-ok": "1" }, "lazy loaded") };
      });

      await act(async () => {
        root.render(
          React.createElement(
            RouteErrorBoundary,
            { resetKey: "/wiki", onReload: () => {} },
            React.createElement(React.Suspense, { fallback: null }, React.createElement(LazyView)),
          ),
        );
        await flush();
      });
      equal(attempts, 1, "lazyRoute ran loader once");
      ok(host.textContent?.includes("Couldn’t load this view"), "lazyRoute rejection shows chunk error fallback");

      failLazy = false;
      const lazyRetryBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Retry"));
      ok(lazyRetryBtn, "Retry button present on lazyRoute fallback");
      await act(async () => {
        lazyRetryBtn.click();
        await flush();
      });
      equal(attempts, 2, "Retry re-invokes lazyRoute loader after reset");
      ok(host.querySelector("[data-lazy-ok='1']"), "Retry mounts recovered lazy component");

      // RouteErrorBoundary resetKey change resets failed lazyRoute before mounting children.
      let navAttempts = 0;
      let failNavLazy = true;
      const LazyNavView = lazyRoute(async () => {
        navAttempts += 1;
        if (failNavLazy) {
          throw new TypeError("Failed to fetch dynamically imported module: https://x/assets/Wiki-4c938f21.js");
        }
        return { default: () => React.createElement("div", { "data-lazy-nav-ok": "1" }, "nav recovered") };
      });

      await act(async () => {
        root.render(
          React.createElement(
            RouteErrorBoundary,
            { resetKey: "/wiki/a", onReload: () => {} },
            React.createElement(React.Suspense, { fallback: null }, React.createElement(LazyNavView)),
          ),
        );
        await flush();
      });
      equal(navAttempts, 1, "LazyNavView ran loader once on /wiki/a");
      ok(host.textContent?.includes("Couldn’t load this view"), "LazyNavView failure shows chunk error fallback");

      failNavLazy = false;
      await act(async () => {
        root.render(
          React.createElement(
            RouteErrorBoundary,
            { resetKey: "/wiki/b", onReload: () => {} },
            React.createElement(React.Suspense, { fallback: null }, React.createElement(LazyNavView)),
          ),
        );
        await flush();
      });
      equal(navAttempts, 2, "resetKey change re-invokes LazyNavView loader without clicking Retry");
      ok(host.querySelector("[data-lazy-nav-ok='1']"), "resetKey change mounts recovered lazy component");
    } finally {
      console.error = origError;
      await act(async () => root.unmount());
    }
  }

  console.log("chunkRecovery checks passed");
}

main().catch((e) => {
  setTimeout(() => {
    throw e;
  });
});
