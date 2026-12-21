import { createContext, useCallback, useContext, useEffect, useRef, type ReactNode, type RefCallback } from "react";

/** Register actual rendered links, not raw message text (code, tool output,
 * quoted URLs and withheld bodies must not become lookup requests). */
export const ObserveIssue = createContext<((id: string) => () => void) | null>(null);

export function IssueReference({ id, children }: { id: string; children: (ref: RefCallback<HTMLElement>) => ReactNode }) {
  const observe = useContext(ObserveIssue);
  useEffect(() => observe?.(id), [observe, id]);

  // A scope refresh replaces the control with inert text. Transfer focus
  // across that replacement only, never back from another control.
  const focused = useRef<string | null>(null);
  const keepFocus = useCallback((node: HTMLElement | null) => {
    if (!node) return;
    if (focused.current === id && document.activeElement === document.body) {
      if (node.tagName === "SPAN") node.tabIndex = -1;
      node.focus({ preventScroll: true });
    }
    return () => { focused.current = document.activeElement === node ? id : null; };
  }, [id]);
  return children(keepFocus);
}
