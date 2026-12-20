import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { get } from "../../lib/api/http";
import { ApiError } from "../../lib/apiError";
import type { Resource } from "../../lib/cacheCore";
import { privateReadsAllowed } from "../../lib/privateSession";
import type { IssueCard } from "../../lib/types";

export const SEARCH_LIMIT = 8;
const TYPING_DELAY_MS = 75;
const separatedId = /^([a-z][a-z0-9]{0,15})(?:[\t\n\v\f\r ]+|[\t\n\v\f\r ]*[-\u2010-\u2014][\t\n\v\f\r ]*)([0-9]{1,9})$/i;
const compactId = /^[a-z][a-z0-9]*[0-9]$/i;

export type IssueSearchHit = Pick<IssueCard, "id" | "project" | "title" | "status" | "container"> & { type?: string };
type Results = { issues: IssueSearchHit[]; ambiguous: boolean; more: boolean };
const idle: Results = { issues: [], ambiguous: false, more: false };

/** Keep only the first page in each rank, preserving workspace order within a rank. */
function rankIssues(cards: IssueCard[], query: string): Results {
  const q = query.toLowerCase();
  const separated = separatedId.exec(q);
  const candidate = separated ? `${separated[1]}-${separated[2]}` : null;
  const compact = compactId.test(q);
  const ranks: IssueCard[][] = [[], [], [], [], []];
  let compactExact = 0;
  let count = 0;
  for (const card of cards) {
    const id = card.id.toLowerCase();
    const short = compact ? id.replace("-", "") : "";
    if (short === q) compactExact++;
    let rank: number;
    if (id === q) rank = 0;
    else if (id === candidate || short === q) rank = 1;
    else if (id.startsWith(q) || (candidate && id.startsWith(candidate)) || short.startsWith(q)) rank = 2;
    else if (card.title.toLowerCase().includes(q)) rank = 3;
    else if ([card.owner ?? "", ...(card.tags ?? [])].join(" ").toLowerCase().includes(q)) rank = 4;
    else continue;
    count++;
    if (ranks[rank].length < SEARCH_LIMIT) ranks[rank].push(card);
  }
  const issues: IssueSearchHit[] = [];
  for (const group of ranks) {
    for (const { id, project, title, status, container, work, work_type } of group) {
      issues.push({ id, project, title, status, container, type: work?.type ?? work_type ?? undefined });
      if (issues.length === SEARCH_LIMIT) break;
    }
    if (issues.length === SEARCH_LIMIT) break;
  }
  return { issues, more: count > SEARCH_LIMIT, ambiguous: compactExact > 1 };
}

function valid(result: Results): boolean {
  return typeof result?.ambiguous === "boolean" && typeof result.more === "boolean" &&
    Array.isArray(result.issues) && result.issues.length <= SEARCH_LIMIT &&
    result.issues.every((hit) => typeof hit?.id === "string" && hit.id &&
      typeof hit.project === "string" && hit.project && typeof hit.title === "string" &&
      typeof hit.status === "string" && typeof hit.container === "boolean" &&
      (hit.type === undefined || typeof hit.type === "string"));
}

const unsubscribe = () => () => {};
const noSnapshot = () => null;

/** Passive reads must not keep the full workspace list alive after its last consumer leaves. */
export function useIssueSearch(catalog: Resource<IssueCard[]>, query: string) {
  const [legacy, setLegacy] = useState(false);
  const tooLong = query.length > 512 || (query.length > 256 && [...query].length > 256);
  const active = !!query && !tooLong && privateReadsAllowed();
  const version = useSyncExternalStore(
    active && !legacy ? catalog.watch : unsubscribe,
    active && !legacy ? catalog.observationVersion : noSnapshot,
  );
  const snapshot = useSyncExternalStore(
    active && legacy ? catalog.subscribe : unsubscribe,
    active && legacy ? catalog.get : noSnapshot,
  );
  const pending = catalog.batchPending;
  const local = active && !pending && (legacy || catalog.streamConnected) && catalog.observed()
    ? catalog.settledData(true) : null;
  const ranked = useMemo(() => local ? rankIssues(local, query) : null, [local, query]);
  const request = useMemo(() => version !== null && !pending && !local ? { query, version } : null,
    [version, pending, local, query]);
  const [answer, setAnswer] = useState<{ request: { query: string }; result: Results | null } | null>(null);

  useEffect(() => {
    if (!active) setLegacy(false);
    else if (legacy && !pending && !local && !snapshot?.inFlight && !snapshot?.error) void catalog.revalidate();
  }, [active, legacy, catalog, local, pending, snapshot]);

  useEffect(() => {
    if (!request) {
      setAnswer(null);
      return;
    }
    if (catalog.observationVersion() !== request.version) return;
    const controller = new AbortController();
    const { signal } = controller;
    const finish = (result: Results | null) => {
      if (signal.aborted || catalog.observationVersion() !== request.version) return;
      // The overlapping list was requested first. Its late arrival must not
      // supersede this search (including a refusal) until another list read.
      catalog.invalidatePendingSnapshot();
      setAnswer({ request, result });
    };
    const run = async () => {
      try {
        const result = await get<Results>(`/api/issue-search?q=${encodeURIComponent(request.query)}`, signal);
        finish(valid(result) ? result : null);
      } catch (error) {
        if (signal.aborted || catalog.observationVersion() !== request.version) return;
        // Only older boards without this route may load the original workspace list.
        if (error instanceof ApiError && (error.status === 404 || error.status === 501)) {
          setLegacy(true);
          // Retry once on entry, even if another screen's last list read failed.
          void catalog.revalidate();
        } else finish(null);
      }
    };
    const immediate = separatedId.test(request.query) || compactId.test(request.query);
    const timer = immediate ? undefined : window.setTimeout(run, TYPING_DELAY_MS);
    if (immediate) void run();
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [request, catalog]);

  const remote = answer?.request === request ? answer.result : undefined;
  const failed = tooLong || remote === null ||
    (legacy && !snapshot?.inFlight && !!snapshot?.error);
  return { result: ranked ?? remote ?? idle, failed, loading: active && !ranked && !remote && !failed };
}
