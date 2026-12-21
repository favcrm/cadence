import { createContext, useContext, useEffect, type ReactNode } from "react";

/** Register actual rendered links, not raw message text (code, tool output,
 * quoted URLs and withheld bodies must not become lookup requests). */
export const ObserveIssue = createContext<((id: string) => () => void) | null>(null);

export function IssueReference({ id, children }: { id: string; children: ReactNode }) {
  const observe = useContext(ObserveIssue);
  useEffect(() => observe?.(id), [observe, id]);
  return children;
}
