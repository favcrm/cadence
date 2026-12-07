import { Suspense, useCallback, useEffectEvent, useLayoutEffect, useRef, type ReactNode } from "react";
import { bindPrivateAbort, onPrivateReadsPaused } from "../../../lib/privateSession";
import { useHref } from "../../../lib/useLocation";
import type { Viewer } from "../../projects/work";
import type { readScreenLaunch } from "./screenMount";

export interface ScreenLaunchHint { tag: string; appName: string }

interface StartedScreenLaunch {
  result: ReturnType<typeof readScreenLaunch>;
  signal: AbortSignal;
}

/** A null target marks a shell-owned read without taking a route launch. */
export type TakeRouteScreenLaunch = (href: string | null, consumer: AbortSignal) => StartedScreenLaunch | null;

interface RouteScreenLaunch {
  href: string;
  hint: ScreenLaunchHint;
  take(consumer: AbortSignal): StartedScreenLaunch | null;
  abort(): void;
  invalidate(): void;
}

export function mayPrepareScreenLaunch(viewer: Viewer): boolean {
  return (viewer.operator === true && !viewer.readOnly) || viewer.screenReader === true;
}
/** Own the first app launch above Suspense until the shell picks it up. */
export function ScreenLaunchRoute({ installId, hint, viewer, fallback, children }: {
  installId: string;
  hint?: ScreenLaunchHint;
  viewer: Viewer;
  children: (take: TakeRouteScreenLaunch) => ReactNode;
  fallback: ReactNode;
}) {
  const href = useHref();
  const pending = useRef<RouteScreenLaunch | null>(null);
  const shellStarted = useRef(false);
  const start = useEffectEvent(() => {
    if (!hint || !mayPrepareScreenLaunch(viewer) || href.includes("?")) return;
    const controller = new AbortController();
    const signal = controller.signal;
    // The renderer and receipt parser stay out of the board's eager bundle.
    const result = import("./screenMount").then(({ readScreenLaunch }) => {
      signal.throwIfAborted();
      return readScreenLaunch({ installId, ...hint }, signal);
    });
    // The shell still receives the rejection when it claims the request.
    void result.catch(() => {});
    const discard = () => { void result.then((launch) => launch?.mount.discard(), () => {}); };
    const abort = () => controller.abort();
    const unlisten = onPrivateReadsPaused(abort);
    signal.addEventListener("abort", () => {
      unlisten();
      discard();
    }, { once: true });
    let claimed = false;
    let invalidated = false;
    pending.current = {
      href, hint,
      take(consumer) {
        if (signal.aborted || claimed) return null;
        claimed = true;
        bindPrivateAbort(controller, consumer);
        return { result, signal };
      },
      abort,
      invalidate() {
        if (invalidated) return;
        invalidated = true;
        // A query change can keep a claimed installation scope, not its frame.
        if (claimed) discard();
        else abort();
      },
    };
  });

  useLayoutEffect(() => () => {
    pending.current?.abort();
    pending.current = null;
    shellStarted.current = false;
  }, [installId, viewer.operator, viewer.readOnly, viewer.screenReader]);

  // Recheck when the pending route becomes eligible, but never prelaunch
  // once the shell owns its scope read (including legacy and query routes).
  const tag = hint?.tag;
  const appName = hint?.appName;
  useLayoutEffect(() => {
    const attempt = pending.current;
    if (attempt && (attempt.href !== href || attempt.hint.tag !== tag || attempt.hint.appName !== appName)) {
      attempt.invalidate();
      if (!shellStarted.current) pending.current = null;
    }
    if (!pending.current && !shellStarted.current) start();
  }, [appName, href, installId, tag, viewer.operator, viewer.readOnly, viewer.screenReader]);

  const take = useCallback<TakeRouteScreenLaunch>((requestedHref, consumer) => {
    shellStarted.current = true;
    const attempt = pending.current;
    return attempt?.href === requestedHref ? attempt.take(consumer) : null;
  }, []);
  return <Suspense fallback={fallback}>{children(take)}</Suspense>;
}
