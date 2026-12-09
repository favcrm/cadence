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
/** Card height ratio past which revealing the card's top beats snapping to its bottom. */
const TALL_CARD_RATIO = 0.65;

/**
 * Unified stick-to-bottom scroll controller for Home, MemberChat, and Sidebar chat.
 * Observes one stable inner content wrapper (`contentRef`) and the scroller (`scrollRef`),
 * checks `atTail` before upward unpin (so content shrinkage never unpins at the bottom),
 * tracks live-tail smooth glides via time-constant rAF, preserves anchors on prepend,
 * and restores scroll state across sidebar `display: none` collapse/expand.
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
  const ignoreScrollRef = useRef(false);
  const ignoreRafRef = useRef(0);
  const glideRafRef = useRef(0);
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

  const cancelGlide = useCallback(() => {
    if (glideRafRef.current && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(glideRafRef.current);
    }
    glideRafRef.current = 0;
  }, []);

  const setScrollTopImmediate = useCallback((el: HTMLElement, value: number) => {
    if (ignoreRafRef.current && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(ignoreRafRef.current);
      ignoreRafRef.current = 0;
    }
    ignoreScrollRef.current = true;
    el.scrollTop = Math.max(0, value);
    lastScrollTopRef.current = el.scrollTop;
    if (el.clientHeight > 0) {
      lastVisiblePosRef.current = { pinned: pinnedRef.current, scrollTop: el.scrollTop };
    }
    if (typeof requestAnimationFrame === "function") {
      ignoreRafRef.current = requestAnimationFrame(() => {
        ignoreRafRef.current = 0;
        ignoreScrollRef.current = false;
      });
    } else {
      ignoreScrollRef.current = false;
    }
  }, []);

  const syncAway = useCallback((el: HTMLElement) => {
    if (pinnedRef.current || el.clientHeight === 0) {
      setAway(false);
      return;
    }
    const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
    setAway(dist > AWAY_THRESHOLD);
  }, []);

  const scrollToTail = useCallback((kind: ScrollKind = "jump") => {
    const el = scrollRef.current;
    if (!el || el.clientHeight === 0) return;
    if (kind === "jump" || reducedMotion() || typeof requestAnimationFrame !== "function") {
      cancelGlide();
      setScrollTopImmediate(el, tailTop(el.scrollHeight, el.clientHeight));
      return;
    }
    cancelGlide();
    let position = el.scrollTop;
    let last = 0;
    const step = (now: number) => {
      const targetEl = scrollRef.current;
      if (!targetEl || !pinnedRef.current || targetEl.clientHeight === 0) {
        glideRafRef.current = 0;
        return;
      }
      const target = tailTop(targetEl.scrollHeight, targetEl.clientHeight);
      if (target <= position || target - position < 1) {
        setScrollTopImmediate(targetEl, target);
        glideRafRef.current = 0;
        return;
      }
      const dt = last ? Math.min(now - last, 50) : 1000 / 60;
      last = now;
      position += (target - position) * (1 - Math.exp(-dt / CATCH_UP_MS));
      setScrollTopImmediate(targetEl, position);
      glideRafRef.current = requestAnimationFrame(step);
    };
    glideRafRef.current = requestAnimationFrame(step);
  }, [cancelGlide, scrollRef, setScrollTopImmediate]);

  const unpinFromUser = useCallback(() => {
    cancelGlide();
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
  }, [cancelGlide, scrollRef, syncAway]);

  const pinToTail = useCallback((kind: ScrollKind) => {
    pinnedRef.current = true;
    setPinnedState(true);
    setUnseen(0);
    setActivity(false);
    setAway(false);
    const el = scrollRef.current;
    if (el && el.clientHeight > 0) {
      lastVisiblePosRef.current = { pinned: true, scrollTop: el.scrollTop };
    }
    scrollToTail(kind);
  }, [scrollRef, scrollToTail]);

  // Reset bookkeeping when switching conversations / scopes.
  useLayoutEffect(() => {
    cancelGlide();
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
  }, [resetKey, cancelGlide]);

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
      if (e.deltaY < -4 && el.scrollHeight > el.clientHeight + 2) unpinFromUser();
    };
    let touchY = 0;
    const onTouchStart = (e: TouchEvent) => {
      touchY = e.touches[0]?.clientY ?? 0;
    };
    const onTouchMove = (e: TouchEvent) => {
      const y = e.touches[0]?.clientY ?? touchY;
      if (y > touchY + 12) unpinFromUser();
      touchY = y;
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "ArrowUp" && e.key !== "PageUp" && e.key !== "Home") return;
      const target = e.target;
      if (!(target instanceof Node) || (target !== el && !el.contains(target))) return;
      if (target instanceof Element && target.closest("textarea, input, [contenteditable='true']")) return;
      unpinFromUser();
    };
    el.addEventListener("wheel", onWheel, { passive: true });
    el.addEventListener("touchstart", onTouchStart, { passive: true });
    el.addEventListener("touchmove", onTouchMove, { passive: true });
    el.addEventListener("keydown", onKey);
    return () => {
      el.removeEventListener("wheel", onWheel);
      el.removeEventListener("touchstart", onTouchStart);
      el.removeEventListener("touchmove", onTouchMove);
      el.removeEventListener("keydown", onKey);
    };
  }, [scrollRef, unpinFromUser]);

  // Observe the single inner content wrapper + the scroller itself.
  useEffect(() => {
    const el = scrollRef.current;
    const content = contentRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    lastHeightRef.current = el.scrollHeight;
    const ro = new ResizeObserver(() => {
      if (el.clientHeight === 0 || anchorRef.current !== null) return;
      const height = el.scrollHeight;
      const grew = height > lastHeightRef.current;
      lastHeightRef.current = height;
      if (pinnedRef.current) {
        if (!glideRafRef.current) {
          setScrollTopImmediate(el, tailTop(height, el.clientHeight));
        }
      } else {
        if (grew) setActivity(true);
        syncAway(el);
      }
    });
    ro.observe(el);
    if (content) ro.observe(content);
    return () => ro.disconnect();
  }, [scrollRef, contentRef, resetKey, collapsed, setScrollTopImmediate, syncAway]);

  // Restore reader scroll anchor after prepending older history.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    const anchor = anchorRef.current;
    anchorRef.current = null;
    if (!el || !anchor) return;
    if (ignoreRafRef.current && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(ignoreRafRef.current);
      ignoreRafRef.current = 0;
    }
    ignoreScrollRef.current = true;
    restoreScrollAnchor(el, anchor);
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
    if (typeof requestAnimationFrame === "function") {
      ignoreRafRef.current = requestAnimationFrame(() => {
        ignoreRafRef.current = 0;
        ignoreScrollRef.current = false;
      });
    } else {
      ignoreScrollRef.current = false;
    }
  }, [items, layoutKey, scrollRef, syncAway]);

  // Handle initial tail landing, pending sends, and stored arrivals by sequence.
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
      if (items.length === 0 || !el || el.clientHeight === 0) return;
      visitedRef.current = true;
      setScrollTopImmediate(el, tailTop(el.scrollHeight, el.clientHeight));
      return;
    }
    if (arrivals === 0) {
      if (grew && pinnedRef.current && !glideRafRef.current) {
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
      if (ignoreRafRef.current && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(ignoreRafRef.current);
      }
    };
  }, [cancelGlide]);

  const onScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el || ignoreScrollRef.current || el.clientHeight === 0) return;
    const cur = el.scrollTop;
    const near = atTail(cur, el.scrollHeight, el.clientHeight);
    const wentUp = cur < lastScrollTopRef.current - 1;
    lastScrollTopRef.current = cur;
    if (near) {
      cancelGlide();
      pinnedRef.current = true;
      setPinnedState(true);
      setUnseen(0);
      setActivity(false);
      setAway(false);
    } else if (wentUp) {
      unpinFromUser();
    } else {
      syncAway(el);
    }
    lastVisiblePosRef.current = { pinned: pinnedRef.current, scrollTop: cur };
  }, [scrollRef, unpinFromUser, cancelGlide, syncAway]);

  const engage = useCallback(() => {
    const el = scrollRef.current;
    const alreadyAtBottom =
      el !== null && Math.abs(el.scrollTop - tailTop(el.scrollHeight, el.clientHeight)) <= 1;
    pinToTail(alreadyAtBottom ? "jump" : "glide");
  }, [pinToTail, scrollRef]);

  const jumpToLatest = useCallback(() => {
    pinToTail("glide");
  }, [pinToTail]);

  const revealElement = useCallback((target: HTMLElement | null) => {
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
    if (reducedMotion() || typeof requestAnimationFrame !== "function") {
      cancelGlide();
      setScrollTopImmediate(el, goal);
      return;
    }
    cancelGlide();
    let position = el.scrollTop;
    let last = 0;
    const step = (now: number) => {
      const targetEl = scrollRef.current;
      if (!targetEl || targetEl.clientHeight === 0) {
        glideRafRef.current = 0;
        return;
      }
      const diff = goal - position;
      if (Math.abs(diff) < 1) {
        setScrollTopImmediate(targetEl, goal);
        glideRafRef.current = 0;
        return;
      }
      const dt = last ? Math.min(now - last, 50) : 1000 / 60;
      last = now;
      position += diff * (1 - Math.exp(-dt / CATCH_UP_MS));
      setScrollTopImmediate(targetEl, position);
      glideRafRef.current = requestAnimationFrame(step);
    };
    glideRafRef.current = requestAnimationFrame(step);
  }, [cancelGlide, pinToTail, scrollRef, setScrollTopImmediate]);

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
