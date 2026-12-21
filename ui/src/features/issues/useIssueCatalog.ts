import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { Resource } from "../../lib/cacheCore";
import type { IssueCard } from "../../lib/types";

const unsubscribe = () => () => {};
const noSnapshot = () => null;

/** Borrow only a live, settled workspace list. A scoped read watches invalidations
 * without itself fetching or retaining the list, except on pre-route boards. */
export function useIssueCatalog(catalog: Resource<IssueCard[]>, active: boolean, includes?: (id: string) => boolean) {
  const [legacy, setLegacy] = useState(false);
  // Search depends on every change. A set of known IDs also watches all
  // scope changes, but an unrelated row cannot supersede its pending proof.
  const observer = useMemo(() => {
    if (!includes) return catalog;
    let revision = catalog.observationVersion();
    return {
      observationVersion: () => revision,
      watch(listener: () => void) {
        revision = catalog.observationVersion();
        return catalog.watch((id) => {
          if (id !== undefined && !includes(id)) return;
          revision = catalog.observationVersion();
          listener();
        });
      },
    };
  }, [catalog, includes]);
  const version = useSyncExternalStore(
    active && !legacy ? observer.watch : unsubscribe,
    active && !legacy ? observer.observationVersion : noSnapshot,
  );
  const snapshot = useSyncExternalStore(
    active && legacy ? catalog.subscribe : unsubscribe,
    active && legacy ? catalog.get : noSnapshot,
  );
  const pending = catalog.batchPending;
  const local = active && !pending && (legacy || catalog.streamConnected) && catalog.observed()
    ? catalog.settledData(true) : null;
  const fallbackToList = useCallback(() => {
    setLegacy(true);
    // Retry once on entry, even if another screen's last list read failed.
    void catalog.revalidate();
  }, [catalog]);
  useEffect(() => {
    if (!active) setLegacy(false);
    else if (legacy && !pending && !local && !snapshot?.inFlight && !snapshot?.error) void catalog.revalidate();
  }, [active, legacy, catalog, local, pending, snapshot]);
  const listFailed = legacy && !snapshot?.inFlight && !!snapshot?.error;
  return { version: pending || local ? null : version, getVersion: observer.observationVersion, local, listFailed, fallbackToList };
}
