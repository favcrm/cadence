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

export type TakeRouteScreenLaunch = (href: string, consumer: AbortSignal) => StartedScreenLaunch | null;

interface RouteScreenLaunch {
  href: string;
  hint: ScreenLaunchHint;
  take(consumer: AbortSignal): StartedScreenLaunch | null;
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
    signal.addEventListener("abort", discard, { once: true });
    const abort = () => controller.abort();
    let claimed = false;
    pending.current = {
      href, hint,
      take(consumer) {
        if (signal.aborted || claimed) return null;
        claimed = true;
        bindPrivateAbort(controller, consumer);
        return { result, signal };
      },
      invalidate() {
        // A query change can keep a claimed installation scope, not its frame.
        if (claimed) discard();
        else abort();
      },
    };
    const unlisten = onPrivateReadsPaused(abort);
    return () => {
      unlisten();
      abort();
      pending.current = null;
    };
  });

  // Publish before a cached shell's passive effect. The effect event samples
  // the committed route; query-only changes do not start a second launch.
  useLayoutEffect(() => start(), [installId, viewer.operator, viewer.readOnly, viewer.screenReader]);
  const tag = hint?.tag;
  const appName = hint?.appName;
  useLayoutEffect(() => {
    const attempt = pending.current;
    if (attempt && (attempt.href !== href || attempt.hint.tag !== tag || attempt.hint.appName !== appName)) {
      pending.current = null;
      attempt.invalidate();
    }
  }, [appName, href, tag]);

  const take = useCallback<TakeRouteScreenLaunch>((requestedHref, consumer) => {
    const attempt = pending.current;
    return attempt?.href === requestedHref ? attempt.take(consumer) : null;
  }, []);
  return <Suspense fallback={fallback}>{children(take)}</Suspense>;
}
