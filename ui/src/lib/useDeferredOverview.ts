import { useEffect, useMemo, useRef } from "react";
import type { ResourceState } from "./cache";
import { resources } from "./resources";
import type { Overview } from "./types";
import { useResource } from "./useResource";

/** Join the optional owner-only projection to the overview consumed by Home. */
export function useDeferredOverview(overview: ResourceState<Overview>, enabled: boolean, wanted: boolean): ResourceState<Overview> {
  const deferred = useResource(resources.localAssignmentTodos);
  const lastRequested = useRef<Overview | null>(null);
  const data = overview.data;
  const marked = data?.local_assignment_todos_deferred === true;

  useEffect(() => {
    if (!enabled || (data && !marked)) {
      lastRequested.current = null;
      resources.localAssignmentTodos.reset();
      return;
    }
    if (wanted && data && marked && lastRequested.current !== data) {
      lastRequested.current = data;
      // A new overview may have overtaken an in-flight projection read.
      void resources.localAssignmentTodos.invalidate();
    }
  }, [data, enabled, marked, wanted]);

  return useMemo(() => {
    if (!data || !marked || !enabled || deferred.data === null) return overview;
    return { ...overview, data: { ...data, local_assignment_todos: deferred.data } };
  }, [overview, data, marked, enabled, deferred.data]);
}
