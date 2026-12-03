import { useEffect, useRef, useState } from "react";
import { onPrivateReadsPaused, privateReadsAllowed, privateSessionGeneration, withPrivateOperation } from "../../lib/privateSession";
import type { Route } from "../../lib/router";
import { wiki, type WikiDiscoveryRow } from "./api";

export function discoveryRoute(row: WikiDiscoveryRow): Route {
  return row.kind === "page"
    ? { screen: "wiki", mode: "browse", path: row.path, query: null }
    : { screen: "wiki", mode: "browse", path: null, query: null, file: row.id, version: row.version };
}

type State =
  | { status: "loading"; key: string }
  | { status: "error"; key: string }
  | { status: "ok"; key: string; rows: WikiDiscoveryRow[] };

/** A reply is owned by its query and private-session generation, and is never reused after a pause. */
export function useWikiDiscovery(query: string, enabled: boolean, delay = 0) {
  const [attempt, setAttempt] = useState(0);
  const cycle = useRef({ enabled: false, query, value: 0 });
  if (cycle.current.enabled !== enabled || cycle.current.query !== query) {
    cycle.current.enabled = enabled;
    cycle.current.query = query;
    cycle.current.value += 1;
  }
  const key = `${privateSessionGeneration()}\u0000${cycle.current.value}\u0000${query}\u0000${attempt}`;
  const [state, setState] = useState<State>({ status: "loading", key });
  useEffect(() => onPrivateReadsPaused(() => setState({ status: "loading", key: "" })), []);
  useEffect(() => {
    if (!enabled || !privateReadsAllowed()) return;
    const controller = new AbortController();
    const stopPause = onPrivateReadsPaused(() => controller.abort());
    setState({ status: "loading", key });
    const timer = window.setTimeout(() => {
      void withPrivateOperation((operation) => wiki.discovery(query, operation), controller.signal)
        .then(({ rows }) => { if (!controller.signal.aborted && privateReadsAllowed()) setState({ status: "ok", key, rows }); })
        .catch(() => { if (!controller.signal.aborted && privateReadsAllowed()) setState({ status: "error", key }); });
    }, delay);
    return () => { window.clearTimeout(timer); stopPause(); controller.abort(); };
  }, [enabled, query, key, delay]);
  return {
    state: enabled && privateReadsAllowed() && state.key === key ? state : { status: "loading" as const, key },
    retry: () => setAttempt((value) => value + 1),
  };
}
