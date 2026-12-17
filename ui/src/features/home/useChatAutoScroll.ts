import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { atTail, tailTop } from "./dock";
import { reducedMotion, type ScrollKind } from "./scrollFollow";
import type { ThreadItem } from "./thread";

/** Distance (px) scrolled away from the bottom before showing the idle jump pill. */
export const AWAY_THRESHOLD = 160;

export interface ScrollAnchor {
  key: string;
  top: number;
}

export interface JumpPillState {
  show: boolean;
  kind: "action_required" | "unseen" | "streaming" | "idle";
}

/** Count newly stored non-pending items past `seenSeq` without miscounting
 *  retired pending rows or older history prepends. */
export function countSeqArrivals(
  items: readonly ThreadItem[],
  seenSeq: number,
): { arrivals: number; maxSeq: number } {
  let maxSeq = seenSeq;
  for (let i = items.length - 1; i >= 0; i--) {
    if (items[i].type === "pending") continue;
    const seq = Number(items[i].key.slice(1));
    if (Number.isFinite(seq) && seq > maxSeq) maxSeq = seq;
    break;
  }
  let arrivals = 0;
  for (let i = items.length - 1; i >= 0; i--) {
    const row = items[i];
    if (row.type === "pending") continue;
    const seq = Number(row.key.slice(1));
    if (!Number.isFinite(seq) || seq <= seenSeq) break;
    arrivals += 1;
  }
  return { arrivals, maxSeq };
}

/** Decide whether the floating Jump-to-Latest pill shows and which state it displays. */
export function resolveJumpPill(
  pinned: boolean,
  unseen: number,
  activity: boolean,
  away: boolean,
  streaming: boolean,
  pendingActions = 0,
): JumpPillState {
  if (pinned) return { show: false, kind: "idle" };
  if (pendingActions > 0) return { show: true, kind: "action_required" };
  if (unseen > 0) return { show: true, kind: "unseen" };
  if (streaming || activity) return { show: true, kind: "streaming" };
  if (away) return { show: true, kind: "idle" };
  return { show: false, kind: "idle" };
}

/** Capture the first visible `[data-item-key]` row relative to the scroller's top edge. */
export function captureScrollAnchor(el: HTMLElement): ScrollAnchor | null {
  const listTop = el.getBoundingClientRect().top;
  const rows = el.querySelectorAll<HTMLElement>("[data-item-key]");
  for (let i = 0; i < rows.length; i++) {
    const rect = rows[i].getBoundingClientRect();
    if (rect.bottom > listTop) {
      return { key: rows[i].dataset.itemKey ?? "", top: rect.top - listTop };
    }
  }
  return null;
}

/** Restore a captured `[data-item-key]` row to its prior viewport offset after a prepend. */
export function restoreScrollAnchor(el: HTMLElement, anchor: ScrollAnchor | null): void {
  if (!anchor || anchor.key === "") return;
  const rows = el.querySelectorAll<HTMLElement>("[data-item-key]");
  let target: HTMLElement | null = null;
  for (let i = 0; i < rows.length; i++) {
    if (rows[i].dataset.itemKey === anchor.key) {
      target = rows[i];
      break;
    }
  }
  if (!target) return;
  const listTop = el.getBoundingClientRect().top;
  const now = target.getBoundingClientRect().top - listTop;
  if (now !== anchor.top) el.scrollTop += now - anchor.top;
}

export interface ChatAutoScrollResult {
  unseen: number;
  pill: JumpPillState;
  onScroll: () => void;
  engage: () => void;
  jumpToLatest: () => void;
  scrollToTail: (kind?: ScrollKind) => void;
  revealElement: (target: HTMLElement | null) => void;
  captureAnchor: () => void;
}

/** Time constant (ms) for frame-rate-independent exponential tail following. */
const CATCH_UP_MS = 70;
/** Watchdog timeout (ms) before a stalled rAF glide falls back to an immediate jump. */
const GLIDE_STALL_MS = 120;
/** Timeout (ms) before a pending ignore-scroll lock is released if rAF stalls. */
const IGNORE_CLEAR_MS = 80;
/** Debounce window (ms) for DOM-mutation tail drift recovery when ResizeObserver misses or stalls. */
const MUTATION_FALLBACK_MS = 60;
/** Card height ratio past which revealing the card's top beats snapping to its bottom. */
const TALL_CARD_RATIO = 0.65;

/** Whether the hosting document is currently hidden (rAF / ResizeObserver may be throttled). */
export function isDocumentHidden(): boolean {
  return typeof document !== "undefined" && (document.hidden || document.visibilityState === "hidden");
}

/**
 * Unified stick-to-bottom scroll controller for Home, MemberChat, and Sidebar chat.
 * Observes one stable inner content wrapper (`contentRef`) and the scroller (`scrollRef`),
 * checks `atTail` before upward unpin (so content shrinkage never unpins at the bottom),
 * tracks live-tail smooth glides via time-constant rAF with a stall watchdog, recovers
 * from throttled/late hydration expansion, preserves anchors on prepend, and restores
 * scroll state across sidebar `display: none` collapse/expand.
 */
export function useChatAutoScroll({
  scrollRef,
  contentRef,
  items,
  resetKey,
  streaming,
  collapsed = false,
  layoutKey,
  pendingActions = 0,
}: {
  scrollRef: RefObject<HTMLElement | null>;
  contentRef: RefObject<HTMLElement | null>;
  items: readonly ThreadItem[];
  resetKey: string;
  streaming: boolean;
  collapsed?: boolean;
  layoutKey?: number | string;
  pendingActions?: number;
}): ChatAutoScrollResult {
  const pinnedRef = useRef(true);
  const visitedRef = useRef(false);
  const seenSeqRef = useRef(0);
  const prevLenRef = useRef(0);
  const lastScrollTopRef = useRef(0);
  const programmaticTopRef = useRef<number | null>(null);
  const ignoreRafRef = useRef(0);
  const ignoreTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const glideRafRef = useRef(0);
  const glideTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mutationTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pointerScrollingRef = useRef(false);
  const roFiredRef = useRef(false);
  const anchorRef = useRef<ScrollAnchor | null>(null);
  const anchorRestoredRef = useRef(false);
  const lastHeightRef = useRef(0);
  const lastVisiblePosRef = useRef<{ pinned: boolean; scrollTop: number }>({ pinned: true, scrollTop: 0 });
  const collapsedSnapRef = useRef<{ pinned: boolean; scrollTop: number } | null>(null);
  const prevCollapsedRef = useRef(collapsed);

  const [pinnedState, setPinnedState] = useState(true);
  const [unseen, setUnseen] = useState(0);
  const [activity, setActivity] = useState(false);
  const [away, setAway] = useState(false);

  const clearMutationFallback = useCallback(() => {
    if (mutationTimerRef.current !== null) {
      clearTimeout(mutationTimerRef.current);
      mutationTimerRef.current = null;
    }
  }, []);

  const clearIgnorePending = useCallback(() => {
    if (ignoreRafRef.current && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(ignoreRafRef.current);
    }
    ignoreRafRef.current = 0;
    if (ignoreTimerRef.current !== null) {
      clearTimeout(ignoreTimerRef.current);
      ignoreTimerRef.current = null;
    }
  }, []);

  const scheduleIgnoreClear = useCallback(() => {
    clearIgnorePending();
    if (isDocumentHidden() || typeof requestAnimationFrame !== "function") {
      if (typeof setTimeout === "function") {
        ignoreTimerRef.current = setTimeout(() => {
          ignoreTimerRef.current = null;
          programmaticTopRef.current = null;
        }, 0);
      } else {
        programmaticTopRef.current = null;
      }
      return;
    }
    ignoreRafRef.current = requestAnimationFrame(() => {
      clearIgnorePending();
      programmaticTopRef.current = null;
    });
    if (typeof setTimeout === "function") {
      ignoreTimerRef.current = setTimeout(() => {
        clearIgnorePending();
        programmaticTopRef.current = null;
      }, IGNORE_CLEAR_MS);
    }
  }, [clearIgnorePending]);

  const cancelGlide = useCallback(() => {
    if (glideRafRef.current && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(glideRafRef.current);
    }
    glideRafRef.current = 0;
    if (glideTimerRef.current !== null) {
      clearTimeout(glideTimerRef.current);
      glideTimerRef.current = null;
    }
  }, []);

  const setScrollTopImmediate = useCallback(
    (el: HTMLElement, value: number) => {
      clearIgnorePending();
      el.scrollTop = Math.max(0, value);
      const written = el.scrollTop;
      programmaticTopRef.current = written;
      lastScrollTopRef.current = written;
      if (el.clientHeight > 0) {
        lastVisiblePosRef.current = { pinned: pinnedRef.current, scrollTop: written };
      }
      scheduleIgnoreClear();
    },
    [clearIgnorePending, scheduleIgnoreClear],
  );

  const syncAway = useCallback((el: HTMLElement) => {
    if (pinnedRef.current || el.clientHeight === 0) {
      setAway(false);
      return;
    }
    const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
    setAway(dist > AWAY_THRESHOLD);
  }, []);

  const startGlide = useCallback(
    (
      el: HTMLElement,
      getGoal: (targetEl: HTMLElement) => number,
      shouldContinue: () => boolean,
      bidirectional: boolean,
    ) => {
      cancelGlide();
      let position = el.scrollTop;
      let last = 0;

      const armWatchdog = () => {
        if (typeof setTimeout !== "function") return;
        glideTimerRef.current = setTimeout(() => {
          glideTimerRef.current = null;
          if (glideRafRef.current && typeof cancelAnimationFrame === "function") {
            cancelAnimationFrame(glideRafRef.current);
          }
          glideRafRef.current = 0;
          const targetEl = scrollRef.current;
          if (targetEl && targetEl.clientHeight > 0 && shouldContinue()) {
            setScrollTopImmediate(targetEl, getGoal(targetEl));
          }
        }, GLIDE_STALL_MS);
      };

      const step = (now: number) => {
        if (glideTimerRef.current !== null) {
          clearTimeout(glideTimerRef.current);
          glideTimerRef.current = null;
        }
        const targetEl = scrollRef.current;
        if (!targetEl || !shouldContinue() || targetEl.clientHeight === 0) {
          glideRafRef.current = 0;
          return;
        }
        const target = getGoal(targetEl);
        const diff = target - position;
        if (bidirectional ? Math.abs(diff) < 1 : target <= position || diff < 1) {
          setScrollTopImmediate(targetEl, target);
          glideRafRef.current = 0;
          return;
        }
        const dt = last ? Math.min(now - last, 50) : 1000 / 60;
        last = now;
        position += diff * (1 - Math.exp(-dt / CATCH_UP_MS));
        setScrollTopImmediate(targetEl, position);
        glideRafRef.current = requestAnimationFrame(step);
        armWatchdog();
      };

      glideRafRef.current = requestAnimationFrame(step);
      armWatchdog();
    },
    [cancelGlide, scrollRef, setScrollTopImmediate],
  );

  const scrollToTail = useCallback(
    (kind: ScrollKind = "jump") => {
      const el = scrollRef.current;
      if (!el || el.clientHeight === 0) return;
      if (kind === "jump" || reducedMotion() || isDocumentHidden() || typeof requestAnimationFrame !== "function") {
        cancelGlide();
        setScrollTopImmediate(el, tailTop(el.scrollHeight, el.clientHeight));
        return;
      }
      startGlide(el, (targetEl) => tailTop(targetEl.scrollHeight, targetEl.clientHeight), () => pinnedRef.current, false);
    },
    [cancelGlide, scrollRef, setScrollTopImmediate, startGlide],
  );

  const unpinFromUser = useCallback(() => {
    cancelGlide();
    clearMutationFallback();
    if (pinnedRef.current) {
      pinnedRef.current = false;
      setPinnedState(false);
    }
    const el = scrollRef.current;
    if (el) {
      if (el.clientHeight > 0) {
        lastVisiblePosRef.current = { pinned: false, scrollTop: el.scrollTop };
      }
      syncAway(el);
    }
  }, [cancelGlide, clearMutationFallback, scrollRef, syncAway]);

  const pinToTail = useCallback(
    (kind: ScrollKind) => {
      clearMutationFallback();
      pinnedRef.current = true;
      setPinnedState(true);
      setUnseen(0);
      setActivity(false);
      setAway(false);
      const el = scrollRef.current;
      if (el) {
        lastScrollTopRef.current = el.scrollTop;
        lastHeightRef.current = el.scrollHeight;
        if (el.clientHeight > 0) {
          lastVisiblePosRef.current = { pinned: true, scrollTop: el.scrollTop };
        }
      }
      scrollToTail(kind);
    },
    [clearMutationFallback, scrollRef, scrollToTail],
  );

  // Reset bookkeeping when switching conversations / scopes.
  useLayoutEffect(() => {
    cancelGlide();
    clearIgnorePending();
    clearMutationFallback();
    programmaticTopRef.current = null;
    pointerScrollingRef.current = false;
    roFiredRef.current = false;
    pinnedRef.current = true;
    visitedRef.current = false;
    seenSeqRef.current = 0;
    prevLenRef.current = 0;
    lastScrollTopRef.current = 0;
    anchorRef.current = null;
    anchorRestoredRef.current = false;
    lastHeightRef.current = 0;
    lastVisiblePosRef.current = { pinned: true, scrollTop: 0 };
    collapsedSnapRef.current = null;
    setPinnedState(true);
    setUnseen(0);
    setActivity(false);
    setAway(false);
  }, [resetKey, cancelGlide, clearIgnorePending, clearMutationFallback]);

  // Preserve scroll position & pin across `display: none` collapse/reopen.
  useLayoutEffect(() => {
    const wasCollapsed = prevCollapsedRef.current;
    prevCollapsedRef.current = collapsed;
    if (!wasCollapsed && collapsed) {
      collapsedSnapRef.current = { ...lastVisiblePosRef.current };
      cancelGlide();
      return;
    }
    if (wasCollapsed && !collapsed) {
      const snap = collapsedSnapRef.current;
      collapsedSnapRef.current = null;
      const restore = () => {
        const el = scrollRef.current;
        if (!el || el.clientHeight === 0) return;
        if (!snap || snap.pinned) {
          pinnedRef.current = true;
          setPinnedState(true);
          setScrollTopImmediate(el, tailTop(el.scrollHeight, el.clientHeight));
        } else {
          pinnedRef.current = false;
          setPinnedState(false);
          setScrollTopImmediate(el, snap.scrollTop);
          syncAway(el);
        }
      };
      restore();
      if (typeof requestAnimationFrame === "function") {
        const id = requestAnimationFrame(restore);
        return () => cancelAnimationFrame(id);
      }
    }
  }, [collapsed, cancelGlide, scrollRef, setScrollTopImmediate, syncAway]);

  // Upward user input listeners (wheel, touch, scroller-scoped keyboard).
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (e.deltaY < -0.5 && el.scrollHeight > el.clientHeight + 2) unpinFromUser();
    };
    let touchAnchorY = 0;
    const onTouchStart = (e: TouchEvent) => {
      touchAnchorY = e.touches[0]?.clientY ?? 0;
    };
    const onTouchMove = (e: TouchEvent) => {
      const y = e.touches[0]?.clientY ?? touchAnchorY;
      if (y < touchAnchorY) {
        touchAnchorY = y;
      } else if (y - touchAnchorY > 8 && el.scrollHeight > el.clientHeight + 2) {
        unpinFromUser();
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "ArrowUp" && e.key !== "PageUp" && e.key !== "Home") return;
      const target = e.target;
      if (!(target instanceof Node) || (target !== el && !el.contains(target))) return;
      if (target instanceof Element && target.closest("textarea, input, [contenteditable='true']")) return;
      unpinFromUser();
    };
    const onPointerDown = (e: PointerEvent) => {
      if (el.scrollHeight <= el.clientHeight + 2) return;
      const rect = el.getBoundingClientRect();
      if (e.target === el || e.clientX >= rect.right - 20) {
        pointerScrollingRef.current = true;
        cancelGlide();
      }
    };
    const onPointerEnd = () => {
      pointerScrollingRef.current = false;
    };
    el.addEventListener("wheel", onWheel, { passive: true });
    el.addEventListener("touchstart", onTouchStart, { passive: true });
    el.addEventListener("touchmove", onTouchMove, { passive: true });
    el.addEventListener("keydown", onKey);
    el.addEventListener("pointerdown", onPointerDown);
    if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
      window.addEventListener("pointerup", onPointerEnd);
      window.addEventListener("pointercancel", onPointerEnd);
    }
    return () => {
      el.removeEventListener("wheel", onWheel);
      el.removeEventListener("touchstart", onTouchStart);
      el.removeEventListener("touchmove", onTouchMove);
      el.removeEventListener("keydown", onKey);
      el.removeEventListener("pointerdown", onPointerDown);
      if (typeof window !== "undefined" && typeof window.removeEventListener === "function") {
        window.removeEventListener("pointerup", onPointerEnd);
        window.removeEventListener("pointercancel", onPointerEnd);
      }
    };
  }, [cancelGlide, scrollRef, unpinFromUser]);

  // Observe inner content + scroller size, DOM mutations, tab visibility, and font readiness.
  const hasItems = items.length > 0;
  useEffect(() => {
    const el = scrollRef.current;
    const content = contentRef.current;
    // Leave empty threads at the top so Day-0 welcome/pairing cards are not scrolled off-screen on resize.
    if (!el || !hasItems) return;
    let alive = true;
    lastHeightRef.current = el.scrollHeight;

    const snapIfPinnedAndDrifted = () => {
      if (!alive || !pinnedRef.current || pointerScrollingRef.current || glideRafRef.current || anchorRef.current !== null) return;
      if (el.clientHeight === 0) return;
      const target = tailTop(el.scrollHeight, el.clientHeight);
      if (Math.abs(el.scrollTop - target) > 1) {
        lastHeightRef.current = el.scrollHeight;
        setScrollTopImmediate(el, target);
      }
    };

    const ro =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => {
            roFiredRef.current = true;
            clearMutationFallback();
            if (el.clientHeight === 0 || anchorRef.current !== null) return;
            const height = el.scrollHeight;
            const grew = height > lastHeightRef.current;
            lastHeightRef.current = height;
            if (pinnedRef.current && !pointerScrollingRef.current) {
              if (!glideRafRef.current) {
                setScrollTopImmediate(el, tailTop(height, el.clientHeight));
              }
            } else {
              if (grew) setActivity(true);
              syncAway(el);
            }
          })
        : null;
    ro?.observe(el);
    if (content) ro?.observe(content);

    let mo: MutationObserver | null = null;
    if (content && typeof MutationObserver !== "undefined") {
      mo = new MutationObserver(() => {
        if (!pinnedRef.current || pointerScrollingRef.current || glideRafRef.current || anchorRef.current !== null) return;
        roFiredRef.current = false;
        if (mutationTimerRef.current !== null || typeof setTimeout !== "function") return;
        mutationTimerRef.current = setTimeout(() => {
          mutationTimerRef.current = null;
          if (!roFiredRef.current) snapIfPinnedAndDrifted();
        }, MUTATION_FALLBACK_MS);
      });
      mo.observe(content, { childList: true, subtree: true });
    }

    const onVisibilityChange = () => {
      if (!alive || isDocumentHidden()) return;
      if (!pinnedRef.current || anchorRef.current !== null || el.clientHeight === 0) return;
      const target = tailTop(el.scrollHeight, el.clientHeight);
      if (Math.abs(el.scrollTop - target) > 1) {
        cancelGlide();
        lastHeightRef.current = el.scrollHeight;
        setScrollTopImmediate(el, target);
      }
    };
    if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
      document.addEventListener("visibilitychange", onVisibilityChange);
    }

    if (
      typeof document !== "undefined" &&
      document.fonts &&
      document.fonts.ready &&
      typeof document.fonts.ready.then === "function"
    ) {
      void document.fonts.ready.then(
        () => {
          snapIfPinnedAndDrifted();
        },
        () => undefined,
      );
    }

    return () => {
      alive = false;
      clearMutationFallback();
      ro?.disconnect();
      mo?.disconnect();
      if (typeof document !== "undefined" && typeof document.removeEventListener === "function") {
        document.removeEventListener("visibilitychange", onVisibilityChange);
      }
    };
  }, [
    scrollRef,
    contentRef,
    resetKey,
    collapsed,
    hasItems,
    cancelGlide,
    clearMutationFallback,
    setScrollTopImmediate,
    syncAway,
  ]);

  // Restore reader scroll anchor after prepending older history.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    const anchor = anchorRef.current;
    anchorRef.current = null;
    if (!el || !anchor) return;
    clearIgnorePending();
    restoreScrollAnchor(el, anchor);
    programmaticTopRef.current = el.scrollTop;
    anchorRestoredRef.current = true;
    lastHeightRef.current = el.scrollHeight;
    lastScrollTopRef.current = el.scrollTop;
    if (!atTail(el.scrollTop, el.scrollHeight, el.clientHeight)) {
      pinnedRef.current = false;
      setPinnedState(false);
      syncAway(el);
    }
    if (el.clientHeight > 0) {
      lastVisiblePosRef.current = { pinned: pinnedRef.current, scrollTop: el.scrollTop };
    }
    scheduleIgnoreClear();
  }, [items, layoutKey, scrollRef, clearIgnorePending, scheduleIgnoreClear, syncAway]);

  // Synchronous pre-paint initial tail landing when scroller layout is already measured.
  useLayoutEffect(() => {
    if (collapsed || visitedRef.current || anchorRestoredRef.current || items.length === 0) return;
    const el = scrollRef.current;
    if (!el || el.clientHeight === 0) return;
    visitedRef.current = true;
    lastHeightRef.current = el.scrollHeight;
    setScrollTopImmediate(el, tailTop(el.scrollHeight, el.clientHeight));
  }, [items, collapsed, scrollRef, setScrollTopImmediate]);

  // Handle initial tail landing fallback, pending sends, and stored arrivals by sequence.
  useEffect(() => {
    const el = scrollRef.current;
    const { arrivals, maxSeq } = countSeqArrivals(items, seenSeqRef.current);
    const grew = items.length > prevLenRef.current;
    prevLenRef.current = items.length;
    seenSeqRef.current = maxSeq;

    if (anchorRestoredRef.current) {
      anchorRestoredRef.current = false;
      return;
    }
    if (!visitedRef.current) {
      if (collapsed || items.length === 0 || !el || el.clientHeight === 0) return;
      visitedRef.current = true;
      lastHeightRef.current = el.scrollHeight;
      setScrollTopImmediate(el, tailTop(el.scrollHeight, el.clientHeight));
      return;
    }
    if (arrivals === 0) {
      if (
        pinnedRef.current &&
        !glideRafRef.current &&
        (grew || (el && el.clientHeight > 0 && Math.abs(el.scrollTop - tailTop(el.scrollHeight, el.clientHeight)) > 1))
      ) {
        scrollToTail("jump");
      }
      return;
    }
    if (pinnedRef.current) {
      if (!glideRafRef.current) scrollToTail("jump");
    } else {
      setUnseen((n) => n + arrivals);
      if (el) syncAway(el);
    }
  }, [items, collapsed, scrollRef, scrollToTail, setScrollTopImmediate, syncAway]);

  useEffect(() => {
    return () => {
      cancelGlide();
      clearIgnorePending();
      clearMutationFallback();
    };
  }, [cancelGlide, clearIgnorePending, clearMutationFallback]);

  const onScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el || el.clientHeight === 0) return;
    const cur = el.scrollTop;
    if (programmaticTopRef.current !== null) {
      const expected = programmaticTopRef.current;
      if (Math.abs(cur - expected) <= 2) {
        programmaticTopRef.current = null;
        clearIgnorePending();
        lastScrollTopRef.current = cur;
        lastVisiblePosRef.current = { pinned: pinnedRef.current, scrollTop: cur };
        return;
      }
      programmaticTopRef.current = null;
      clearIgnorePending();
      if (cur < expected - 2) {
        lastScrollTopRef.current = cur;
        lastHeightRef.current = el.scrollHeight;
        unpinFromUser();
        return;
      }
    }
    const height = el.scrollHeight;
    const shrunk = height < lastHeightRef.current - 1;
    lastHeightRef.current = height;
    const near = atTail(cur, height, el.clientHeight);
    const wentUp = cur < lastScrollTopRef.current - 1;
    lastScrollTopRef.current = cur;
    if (wentUp) {
      if (shrunk && near && pinnedRef.current) {
        lastVisiblePosRef.current = { pinned: true, scrollTop: cur };
        return;
      }
      unpinFromUser();
      return;
    }
    if (near) {
      if (glideRafRef.current) {
        if (Math.abs(cur - tailTop(height, el.clientHeight)) <= 1) {
          cancelGlide();
        }
      }
      pinnedRef.current = true;
      setPinnedState(true);
      setUnseen(0);
      setActivity(false);
      setAway(false);
    } else {
      syncAway(el);
    }
    lastVisiblePosRef.current = { pinned: pinnedRef.current, scrollTop: cur };
  }, [scrollRef, clearIgnorePending, unpinFromUser, cancelGlide, syncAway]);

  const engage = useCallback(() => {
    const el = scrollRef.current;
    const alreadyAtBottom =
      el !== null && Math.abs(el.scrollTop - tailTop(el.scrollHeight, el.clientHeight)) <= 1;
    pinToTail(alreadyAtBottom ? "jump" : "glide");
  }, [pinToTail, scrollRef]);

  const jumpToLatest = useCallback(() => {
    pinToTail("glide");
  }, [pinToTail]);

  const revealElement = useCallback(
    (target: HTMLElement | null) => {
      const el = scrollRef.current;
      if (!el || !target || !el.contains(target) || el.clientHeight === 0) {
        pinToTail("glide");
        return;
      }
      const targetRect = target.getBoundingClientRect();
      const elRect = el.getBoundingClientRect();
      const maxTop = tailTop(el.scrollHeight, el.clientHeight);
      const cardTop = Math.max(0, Math.min(maxTop, el.scrollTop + (targetRect.top - elRect.top) - 16));
      const goal =
        targetRect.height > el.clientHeight * TALL_CARD_RATIO
          ? cardTop
          : Math.max(0, Math.min(maxTop, el.scrollTop + (targetRect.bottom - elRect.bottom) + 16));
      const atBottomAfter = atTail(goal, el.scrollHeight, el.clientHeight);
      pinnedRef.current = atBottomAfter;
      setPinnedState(atBottomAfter);
      setUnseen(0);
      setActivity(false);
      setAway(!atBottomAfter && el.scrollHeight - goal - el.clientHeight > AWAY_THRESHOLD);
      if (reducedMotion() || isDocumentHidden() || typeof requestAnimationFrame !== "function") {
        cancelGlide();
        setScrollTopImmediate(el, goal);
        return;
      }
      startGlide(el, () => goal, () => true, true);
    },
    [cancelGlide, pinToTail, scrollRef, setScrollTopImmediate, startGlide],
  );

  const captureAnchor = useCallback(() => {
    const el = scrollRef.current;
    if (el) anchorRef.current = captureScrollAnchor(el);
  }, [scrollRef]);

  const pill = resolveJumpPill(pinnedState, unseen, activity, away, streaming, pendingActions);

  return {
    unseen,
    pill,
    onScroll,
    engage,
    jumpToLatest,
    scrollToTail,
    revealElement,
    captureAnchor,
  };
}
