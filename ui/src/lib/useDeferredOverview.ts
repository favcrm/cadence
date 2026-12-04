import { useEffect, useMemo, useRef } from "react";
import type { ResourceState } from "./cache";
import { privateReadsAllowed } from "./privateSession";
import { resources } from "./resources";
import type { Overview } from "./types";
import { useResource } from "./useResource";

type AssignmentRead = { status: "loading" } | { status: "unavailable"; retry?: () => void };
export type AssignmentReadStatus = AssignmentRead["status"];
export type HomeOverview = ResourceState<Overview> & { assignmentRead?: AssignmentRead };

const projection = resources.localAssignmentTodos;
const loading = { status: "loading" } as const;
const unavailable = { status: "unavailable" } as const;
// Retrying a transient failure requires a new successful Overview admission.
const retryable = { ...unavailable, retry: resources.overview.refresh };

/** One owner projection for every committed Overview, shared by the rail, nav and bell. */
export function useDeferredOverview(overview: ResourceState<Overview>, enabled: boolean): HomeOverview {
  const read = useResource(projection);
  const requested = useRef<Overview | null>(null);
  const data = overview.data;
  const marked = data?.local_assignment_todos_deferred === true;
  const expected = enabled && privateReadsAllowed() && marked;
  const fresh = expected && (overview.status === "ok" || overview.status === "empty");

  useEffect(() => {
    if (!fresh) {
      // Changing view hides the rows immediately but does not fork the
      // outstanding proof. A private-session change retires it in the cache.
      if (read.inFlight) return;
      requested.current = null;
      if (!read.discarded && read.status !== "loading") projection.reset();
      return;
    }
    // Let one request settle before taking the latest snapshot. A refusal
    // latches in the private cache until a new private session.
    if (read.discarded || read.inFlight || (requested.current === data && read.status !== "loading")) return;
    requested.current = data;
    projection.reset();
    void projection.refresh();
  }, [data, fresh, read.discarded, read.inFlight, read.status]);

  const current = requested.current === data;
  const rows = fresh && current ? read.data ?? undefined : undefined;
  const assignmentRead = !expected || rows !== undefined ? undefined
    : !fresh || read.discarded ? unavailable
    : current && read.status === "failed" ? retryable
    : loading;
  return useMemo(() => {
    if (!data || !marked) return overview;
    const joined = rows === data.local_assignment_todos ? data : { ...data, local_assignment_todos: rows };
    return joined === data && !assignmentRead ? overview : { ...overview, data: joined, assignmentRead };
  }, [overview, data, marked, rows, assignmentRead]);
}
