import { useCallback, useEffect, useRef, useState } from "react";
import {
  appExplorer,
  workspaceApps,
  APPS_CHANGED_EVENT,
  type HomeInstallation,
  type Installation,
} from "../workspace-apps/workspaceApps";
import { loadFailureMessage, loadWithBackoff } from "../workspace-apps/installationsLoad";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import type { InstallRef } from "./publicDirectoryApi";
import type { Viewer } from "../projects/work";

/** What an install row claims for its catalogue locator: an id, nothing, or
 * an unreadable shape. A malformed locator is neither a match nor proof the
 * id is absent — it defers the miss verdict rather than inventing one. */
export type RowCatalogue = { kind: "id"; id: string } | { kind: "none" } | { kind: "malformed" };
export function rowCatalogue(row: InstallRef): RowCatalogue {
  const locator = row.catalogue;
  if (locator === null || locator === undefined) return { kind: "none" };
  if (typeof locator !== "object" || Array.isArray(locator) || typeof locator.id !== "string") return { kind: "malformed" };
  return { kind: "id", id: locator.id };
}

/** The verified operator list, or the member-readable home rows — never a
 * privileged read for a member, and refreshable for readback. */
export function useBoardInstalls(viewer: Viewer): {
  rows: InstallRef[] | null;
  error: string | null;
  loading: boolean;
  retry: () => void;
  refresh: () => Promise<InstallRef[] | null>;
  accept: (row: Installation) => void;
} {
  const operator = viewer.operator === true;
  const signedIn = viewer.operator !== null;
  const [rows, setRows] = useState<InstallRef[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [tick, setTick] = useState(0);
  const generation = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; generation.current += 1; };
  }, []);
  useEffect(() => {
    const clear = () => {
      generation.current += 1;
      setRows(null); setError(null); setLoading(false);
      setTick((n) => n + 1);
    };
    const stopReset = onPrivateSessionReset(clear);
    const stopPause = onPrivateReadsPaused(clear);
    return () => { stopReset(); stopPause(); };
  }, []);

  // A committed install elsewhere in this session re-reads the private
  // rows — never while reads are paused, never for a guest, and never in a
  // session older than the listener (reset re-subscribes on the tick it
  // bumps; each settled read is guarded by `generation` on commit).
  useEffect(() => {
    if (!signedIn) return;
    const epoch = privateSessionGeneration();
    const bump = () => {
      if (!privateReadsAllowed() || privateSessionGeneration() !== epoch) return;
      setTick((n) => n + 1);
    };
    window.addEventListener(APPS_CHANGED_EVENT, bump);
    return () => window.removeEventListener(APPS_CHANGED_EVENT, bump);
  }, [signedIn, tick]);

  const read = useCallback((signal: AbortSignal, shared: boolean): Promise<InstallRef[]> => {
    const fromOperator = (list: Installation[]): InstallRef[] => list
      .map((row) => ({
        install_id: row.install_id, name: row.name, title: row.title, version: row.version,
        digest: row.digest, catalog_generation: row.catalog_generation, project_link: row.project_link,
        state: row.state, removed: row.removed, catalogue: row.catalogue, project: row.project_link ?? undefined,
        source_kind: row.source_kind ?? null,
        i18n: row.i18n, listing: row.listing,
      }));
    const fromHome = (home: HomeInstallation[]): InstallRef[] => home
      .map((row) => ({
        install_id: row.install_id, name: row.name, title: row.title, version: row.version,
        project_link: row.project ?? "", removed: null, catalogue: row.catalogue ?? null, project: row.project,
        state: row.attention?.state === "removed" ? "removed" : row.attention?.state === "off" ? "disabled" : undefined,
        source_kind: row.source_kind ?? null,
        i18n: row.i18n, listing: row.listing,
      }));
    const once = () => operator
      ? workspaceApps.installations(signal, shared).then(fromOperator)
      : appExplorer.home(signal, shared ? (viewer.readOnly ? "viewer" : "member") : undefined).then((home) => {
        if (!Array.isArray(home?.installations)) throw new Error("Installed apps could not be checked.");
        return fromHome(home.installations);
      });
    return loadWithBackoff(once, { signal });
  }, [operator, viewer.readOnly]);

  useEffect(() => {
    if (!signedIn || !privateReadsAllowed()) { setRows(null); setError(null); setLoading(false); return; }
    const controller = new AbortController();
    const gen = ++generation.current;
    setLoading(true);
    read(controller.signal, true).then(
      (list) => { if (!controller.signal.aborted && generation.current === gen) { setRows(list); setError(null); } },
      (cause: unknown) => { if (!controller.signal.aborted && generation.current === gen) setError(loadFailureMessage(cause)); },
    ).finally(() => { if (!controller.signal.aborted && generation.current === gen) setLoading(false); });
    return () => controller.abort();
  }, [signedIn, tick, read, viewer.access, viewer.readOnly]);

  const refresh = useCallback(async (): Promise<InstallRef[] | null> => {
    const controller = new AbortController();
    const gen = ++generation.current;
    setLoading(true);
    try {
      const list = await read(controller.signal, false);
      if (!mounted.current || generation.current !== gen) return null;
      setRows(list);
      setError(null);
      return list;
    } catch (cause: unknown) {
      if (mounted.current && generation.current === gen) setError(loadFailureMessage(cause));
      return null;
    } finally {
      if (mounted.current && generation.current === gen) setLoading(false);
    }
  }, [read]);
  const accept = (row: Installation) => {
    const confirmed: InstallRef = {
      install_id: row.install_id, name: row.name, title: row.title, version: row.version,
      digest: row.digest, catalog_generation: row.catalog_generation, project_link: row.project_link,
      state: row.state, removed: row.removed, catalogue: row.catalogue, project: row.project_link ?? undefined,
      source_kind: row.source_kind ?? null,
      i18n: row.i18n, listing: row.listing,
    };
    setRows((current) => [...(current ?? []).filter((item) => item.install_id !== row.install_id), confirmed]);
    setError(null);
  };
  return { rows, error, loading, retry: () => setTick((n) => n + 1), refresh, accept };
}
