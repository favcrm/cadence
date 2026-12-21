import { useEffect, useLayoutEffect, useMemo, useState } from "react";
import { get } from "../../lib/api/http";
import { ApiError } from "../../lib/apiError";
import type { Resource } from "../../lib/cacheCore";
import { privateReadsAllowed } from "../../lib/privateSession";
import type { IssueCard } from "../../lib/types";
import { useIssueCatalog } from "../issues/useIssueCatalog";

const BATCH = 64;
const empty = new Map<string, string>();
const ignore = () => {};

/** A message may cite the same ticket in its body and its refs row. Publish
 * one set after all mounts/unmounts in a commit, never from render. */
function useMountedIds() {
  const [key, setKey] = useState("");
  const { observe, includes } = useMemo(() => {
    const counts = new Map<string, number>();
    let queued = false;
    function publish() {
      if (queued) return;
      queued = true;
      queueMicrotask(() => {
        queued = false;
        setKey([...counts.keys()].sort().join(","));
      });
    }
    const observe = (id: string) => {
      if (id.length > 64 || !/^[A-Z][A-Z0-9]*-(?!0$)[0-9]+$/.test(id)) return ignore;
      const count = counts.get(id) ?? 0;
      counts.set(id, count + 1);
      if (!count) publish();
      return () => {
        const left = counts.get(id)! - 1;
        if (left) counts.set(id, left);
        else { counts.delete(id); publish(); }
      };
    };
    return { observe, includes: (id: string) => counts.has(id) };
  }, []);
  const ids = useMemo(() => new Set(key ? key.split(",") : []), [key]);
  return { ids, observe, includes };
}

type Answer = { version: number; ids: Set<string>; projects: Map<string, string> | null };

export function useThreadIssueProjects(
  catalog: Resource<IssueCard[]>,
  drawerId?: string | null,
  onDrawerTarget?: (target: Pick<IssueCard, "id" | "project"> | null) => void,
) {
  const { ids, observe, includes } = useMountedIds();
  // A deep link or a nested drawer selection may have no message reference.
  useEffect(() => drawerId ? observe(drawerId) : undefined, [drawerId, observe]);
  const { version, getVersion, local, fallbackToList } = useIssueCatalog(catalog, ids.size > 0 && privateReadsAllowed(), includes);
  const [answer, setAnswer] = useState<Answer | null>(null);
  const current = answer?.version === version ? answer : null;
  const borrowed = useMemo(() => {
    if (!local) return null;
    const projects = new Map<string, string>();
    for (const card of local) {
      if (ids.has(card.id)) projects.set(card.id, card.project);
      if (projects.size === ids.size) break;
    }
    return projects;
  }, [local, ids]);

  useEffect(() => {
    if (version === null) {
      setAnswer(null);
      return;
    }
    if (current?.ids === ids || getVersion() !== version) return;
    const controller = new AbortController();
    const { signal } = controller;
    const stale = () => signal.aborted || getVersion() !== version;
    const run = async () => {
      // Retain both hits and misses only while mounted in this read epoch.
      const projects = new Map<string, string>();
      const missing: string[] = [];
      for (const id of ids) {
        const project = current?.projects?.get(id);
        if (project) projects.set(id, project);
        else if (!current?.projects || !current.ids.has(id)) missing.push(id);
      }
      // Retire departed hits and misses before awaiting a different batch.
      // Their events are no longer observed, even if the user switches back.
      const reused = ids.size - missing.length;
      if (current?.projects && missing.length && reused < current.ids.size) {
        const kept = new Set([...current.ids].filter((id) => ids.has(id)));
        setAnswer(reused ? { version, ids: kept, projects } : null);
        return;
      }
      try {
        for (let i = 0; i < missing.length; i += BATCH) {
          const batch = missing.slice(i, i + BATCH);
          const result = await get<{ issues: Pick<IssueCard, "id" | "project">[] }>(
            `/api/issue-projects?id=${batch.join("&id=")}`, signal,
          );
          if (stale()) return;
          if (!Array.isArray(result?.issues) || result.issues.length > batch.length) throw new Error("Invalid issue projects");
          for (const row of result.issues) {
            if (!batch.includes(row?.id) || projects.has(row.id) || typeof row.project !== "string" || !row.project.trim()) {
              throw new Error("Invalid issue project");
            }
            projects.set(row.id, row.project);
          }
        }
      } catch (error) {
        if (stale()) return;
        if (error instanceof ApiError && (error.status === 404 || error.status === 501)) {
          fallbackToList();
          return;
        }
        // Fail closed, but do not turn a transport failure into proven misses.
        catalog.invalidatePendingSnapshot();
        setAnswer({ version, ids, projects: null });
        return;
      }
      if (stale()) return;
      if (missing.length) catalog.invalidatePendingSnapshot();
      setAnswer({ version, ids, projects });
    };
    void run();
    return () => controller.abort();
  }, [catalog, version, getVersion, ids, current, fallbackToList]);

  const issueProjects = borrowed ?? current?.projects ?? empty;
  const project = drawerId ? issueProjects.get(drawerId) : undefined;
  // Publish only the selected placement, not a second copy of the catalog.
  // Withdraw it before paint on any scope change, denial or unmount.
  useLayoutEffect(() => {
    if (!drawerId || !project || !onDrawerTarget) return;
    onDrawerTarget({ id: drawerId, project });
    return () => onDrawerTarget(null);
  }, [drawerId, project, onDrawerTarget]);
  return { observe, issueProjects };
}
