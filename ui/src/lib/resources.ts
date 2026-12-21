import { api, ApiError, type HostedApprovalRequest, type MyWorkMembership, type MyWorkPayload, type WriteResp } from "./api";
import { errorMessage } from "./apiError";
import {
  fetchApprovalRequestResult,
  fetchHostedGateResult,
  parseApprovalGateKey,
  type HostedGateResourceResult,
} from "./hostedGate";
import { normalizeAgentsPayload } from "./agentOn";
import { myWorkApiQuery, myWorkViewKey, type MyWorkView } from "./myWorkQuery";
import { QueryCache, type Resource } from "./cache";
import { isHistoryUnsupportedError } from "../features/issues/model";
import { loadThread, type PageReader, type ThreadState } from "../features/home/thread";
import { onPrivateReadsPaused, onPrivateSessionReset, privateFetch, privateReadsAllowed, usingPrivateOperation } from "./privateSession";
import { sessionHeaders } from "./sessionKey";

/** Page reads of one agent's thread. */
export function threadReader(alias: string): PageReader {
  return {
    after: (after, limit) => api.thread(alias, { after, limit }),
    tail: (limit) => api.thread(alias, { tail: true, limit }),
    before: (before, limit) => api.thread(alias, { before, limit }),
  };
}
import type {
  AgentsPayload,
  AppDetail,
  AppOutputsPayload,
  AppRow,
  AppRun,
  Connection,
  ConnectionProvider,
  ConnectionsPayload,
  HostedLocalAssignmentTodo,
  IssueCard,
  IssueDetail,
  IssueHistoryEntry,
  LinkRef,
  MasterState,
  MilestoneRow,
  OutboxItem,
  Overview,
  Project,
  ProjectReviewWorkflowLookup,
  WorkflowRow,
} from "./types";

/** The app's one query cache — every screen reads its stores from here. */
export const cache = new QueryCache();

// Project hints are observations about *other* tickets. A write receipt proves
// the source was saved, not that its neighbors haven't moved in the meantime.
// Track only detail GETs. Never mutate the source cache on a neighbor event:
// doing so would also supersede an outstanding 403/404 for the source.
type RelationChanges = ReadonlyMap<string, string | null>;
const relationChanges = new WeakMap<IssueDetail, RelationChanges>();
const pendingReads = new Set<Map<string, string | null>>();
const relationListeners = new Set<() => void>();
const unchanged: RelationChanges = new Map();

function* relations(detail: IssueDetail): Iterable<LinkRef> {
  if (!detail.links) return;
  for (const refs of Object.values(detail.links)) {
    if (Array.isArray(refs)) yield* refs;
    else if (refs) yield refs;
  }
}

async function readIssueDetail(id: string) {
  const changes = new Map<string, string | null>();
  pendingReads.add(changes);
  try {
    const detail = await api.issue(id);
    // A slow GET can cross a burst of unrelated changes. Only retain events
    // about the links in this response, never a second workspace catalog.
    let relevant: Map<string, string | null> | undefined;
    if (changes.size) {
      for (const ref of relations(detail)) {
        const project = changes.get(ref.id);
        if (project !== undefined && project !== ref.project) (relevant ??= new Map()).set(ref.id, project);
      }
    }
    relationChanges.set(detail, relevant ?? unchanged);
    return detail;
  } finally {
    pendingReads.delete(changes);
  }
}

export function subscribeRelations(listener: () => void) {
  relationListeners.add(listener);
  return () => { relationListeners.delete(listener); };
}

export function changesSinceRead(detail: IssueDetail) {
  return relationChanges.get(detail);
}

export function noteRelationChange(id: string, project: string | null) {
  for (const pending of pendingReads) pending.set(id, project);
  // Include idle details for Back, without fetching them. Only publish to
  // mounted readers when a cached relation's destination actually changed.
  let notify = false;
  cache.forEachResource<IssueDetail>("issue", (resource) => {
    const detail = resource.get().data;
    if (!detail?.links) return;
    const changes = relationChanges.get(detail);
    if (!changes || changes.get(id) === project) return;
    for (const ref of relations(detail)) {
      if (ref.id !== id || ref.project === project) continue;
      relationChanges.set(detail, new Map(changes).set(id, project));
      notify ||= resource.observed();
      break;
    }
  });
  if (notify) for (const listener of relationListeners) listener();
}

let connectionsListPartial = false;

const unavailablePrivateRecord = (error: unknown) => error instanceof ApiError &&
  (error.status === 401 || error.status === 403 || error.status === 404);

/** Hosted-only projections. Native connection routes reject query parameters. */
function readHostedConnections(
  path: string,
  errorFallback: string,
  invalidMessage: string,
): Promise<ConnectionsPayload> {
  return usingPrivateOperation(undefined, async (operation) => {
    const response = await privateFetch(path, {
      credentials: "same-origin",
      cache: "no-store",
      headers: sessionHeaders(),
    }, operation);
    const body: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) {
      throw new ApiError(errorMessage(body, errorFallback), response.status);
    }
    if (!body || typeof body !== "object" || !("connections" in body) || !Array.isArray(body.connections)) {
      throw new ApiError(invalidMessage, 502);
    }
    return body as ConnectionsPayload;
  });
}

function readHostedSmtpConnections(): Promise<ConnectionsPayload> {
  return readHostedConnections(
    "/api/connections?scope=smtp",
    "Email accounts could not be loaded.",
    "The server returned an invalid email account list.",
  );
}

function readHostedConnectionsSummary(): Promise<ConnectionsPayload> {
  return readHostedConnections(
    "/api/connections?view=summary",
    "Connections could not be loaded.",
    "The server returned an invalid connections list.",
  );
}

function projectConnectionsListPayload(payload: ConnectionsPayload): Connection[] {
  connectionsListPartial = payload.connections_unavailable !== undefined;
  resources.connectionsPartial.write(() => ({ partial: connectionsListPartial }));
  return payload.connections;
}

let myWorkController: AbortController | null = null;
const unavailableIssueListeners = new Set<(id: string) => void>();

/** Rows per page, and the most one request may ask for. */
export const MY_WORK_PAGE = 50;
const MY_WORK_PAGE_MAX = 100;
/** A refresh re-reads at most this many rows; past it the list restarts at one page. */
const MY_WORK_REFRESH_MAX = 500;

/** The list as loaded: the server's pages, joined, and the view they answer. */
export interface MyWorkList extends MyWorkPayload {
  viewKey: string;
}

let myWorkView: MyWorkView = {};

function abortMyWorkRead(): void {
  myWorkController?.abort();
}

onPrivateReadsPaused(abortMyWorkRead);
onPrivateSessionReset(abortMyWorkRead);

/**
 * Reads the current view. A refresh of the view already shown re-reads as
 * many rows as are loaded, up to MY_WORK_REFRESH_MAX, so a live update or
 * Refresh keeps the rows "Load more" added; past that bound it restarts at
 * one page.
 */
async function readMyWork(): Promise<MyWorkList> {
  abortMyWorkRead();
  const controller = new AbortController();
  myWorkController = controller;
  const view = myWorkView;
  const viewKey = myWorkViewKey(view);
  const shown = resources.myWork.get().data;
  const loaded = shown?.viewKey === viewKey ? shown.issues.length : 0;
  const want = Math.max(MY_WORK_PAGE, loaded > MY_WORK_REFRESH_MAX ? 0 : loaded);
  try {
    let body = await api.myWork(myWorkApiQuery(view, { limit: Math.min(want, MY_WORK_PAGE_MAX) }), controller.signal);
    while (body.next_cursor && body.issues.length < want) {
      const limit = Math.min(want - body.issues.length, MY_WORK_PAGE_MAX);
      const next = await api.myWork(myWorkApiQuery(view, { cursor: body.next_cursor, limit }), controller.signal);
      body = { ...next, issues: [...body.issues, ...next.issues] };
    }
    return { ...body, viewKey };
  } finally {
    if (myWorkController === controller) myWorkController = null;
  }
}

/** Point the list at `view`. A different view replaces the pending read. */
export function showMyWorkView(view: MyWorkView): void {
  if (myWorkViewKey(view) === myWorkViewKey(myWorkView)) {
    void resources.myWork.revalidate();
    return;
  }
  myWorkView = view;
  void refreshMyWork();
}

/** Explicit refresh replaces the pending read without dropping same-session rows. */
export function refreshMyWork(): Promise<void> {
  abortMyWorkRead();
  resources.myWork.pause();
  return resources.myWork.refresh();
}

let loadingMore: Promise<void> | null = null;

/**
 * Append the next page of the view on screen. A refresh or a view change
 * in the meantime wins: the page is dropped unless it continues the list
 * it was asked for.
 */
export function loadMoreMyWork(): Promise<void> {
  const shown = resources.myWork.get();
  const list = shown.data;
  if (loadingMore || shown.inFlight || !list?.next_cursor || list.viewKey !== myWorkViewKey(myWorkView)) {
    return loadingMore ?? Promise.resolve();
  }
  const cursor = list.next_cursor;
  const view = myWorkView;
  loadingMore = api.myWork(myWorkApiQuery(view, { cursor, limit: MY_WORK_PAGE }))
    .then((next) => {
      resources.myWork.mutate((current) => current.viewKey !== list.viewKey || current.next_cursor !== cursor
        ? current
        : { ...next, viewKey: current.viewKey, issues: [...current.issues, ...next.issues] });
    })
    .finally(() => { loadingMore = null; });
  return loadingMore;
}

export function onIssueUnavailable(listener: (id: string) => void): () => void {
  unavailableIssueListeners.add(listener);
  return () => { unavailableIssueListeners.delete(listener); };
}

function retirePersonalIssue(id: string): void {
  // A current detail denial may be the first signal that project access changed.
  // Retire affected lists before a late read or a header selection can use them.
  cache.forEachResource<IssueCard[]>("issues", (list, project) => {
    const { data, inFlight } = list.get();
    if (inFlight || data?.some((card) => card.id === id)) {
      list.reset();
      if (list.observed()) void list.refresh();
    } else if (project === null) list.notifyWatchers();
  });
  abortMyWorkRead();
  resources.myWork.pause();
  resources.myWork.mutate((body) => ({ ...body, issues: body.issues.filter((row) => row.id !== id) }));
  for (const listener of unavailableIssueListeners) listener(id);
  if (resources.myWork.observed()) void resources.myWork.refresh();
}

/**
 * `GET /api/threads/master` — the master's thread (CAD-328). A fetch
 * loads only what the store does not hold yet and keeps its pending
 * messages; the Home screen streams the rest in (`streamInto`).
 */
const masterThread: Resource<ThreadState> = cache.resource<ThreadState>("thread:master", () =>
  loadThread(threadReader("master"), masterThread.get().data),
);
const assignmentTextFields = ["assignment_id", "client_agent_id", "reported_head_sha", "target_agent_id", "text", "updated_at"] as const;
const assignmentRunnerFields = ["runner_id", "model", "effort", "lane_alias"] as const;

function wireObject(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

const optionalText = (value: unknown) => value == null || typeof value === "string";

function isAssignmentTodo(value: unknown): value is HostedLocalAssignmentTodo {
  const row = wireObject(value);
  if (!row || typeof row.issue_id !== "string" || typeof row.issue_title !== "string" ||
    typeof row.project !== "string" || (row.category !== "blocked" && row.category !== "reviews") ||
    !optionalText(row.runner_label)) return false;
  const assignment = wireObject(row.assignment);
  if (!assignment ||
    (row.category === "reviews" ? assignment.state !== "result" : assignment.state !== "blocked" && assignment.state !== "failed") ||
    (assignment.issue_id !== undefined && assignment.issue_id !== row.issue_id) ||
    !assignmentTextFields.every((key) => optionalText(assignment[key])) ||
    (assignment.generation !== undefined && !Number.isSafeInteger(assignment.generation))) return false;
  if (assignment.deliverable != null) {
    const deliverable = wireObject(assignment.deliverable);
    if (!deliverable || typeof deliverable.type !== "string" || typeof deliverable.ref !== "string") return false;
  }
  for (const key of ["spawn", "resume"] as const) {
    if (assignment[key] == null) continue;
    const runner = wireObject(assignment[key]);
    if (!runner || !assignmentRunnerFields.every((field) => optionalText(runner[field]))) return false;
  }
  return true;
}

const localAssignmentTodos = cache.resource<HostedLocalAssignmentTodo[]>(
  "localAssignmentTodos",
  async () => {
    const rows = wireObject(await api.localAssignmentTodos())?.local_assignment_todos;
    if (!Array.isArray(rows) || !rows.every(isAssignmentTodo)) {
      throw new Error("Invalid assignment updates response");
    }
    return rows;
  },
  {
    isEmpty: (rows) => rows.length === 0,
    discardOnError: unavailablePrivateRecord,
  },
);

const issueCollectionOptions = {
  isEmpty: (rows: IssueCard[]) => rows.length === 0,
  discardOnError: unavailablePrivateRecord,
  discardWhenUnused: true,
};

const pendingIssueReads = new Map<string | null, { omitted?: Set<string> }>();

async function readIssueCollection(project: string | null): Promise<IssueCard[]> {
  const pending: { omitted?: Set<string> } = {};
  pendingIssueReads.set(project, pending);
  try {
    const { issues } = await api.issues(project ?? undefined);
    const omitted = pending.omitted;
    return omitted ? issues.filter((row) => !omitted.has(row.id)) : issues;
  } finally {
    if (pendingIssueReads.get(project) === pending) pendingIssueReads.delete(project);
  }
}

/**
 * The board's resources — one store each, shared by every screen. List
 * names match the `resources` the server lists on `/api/stream` frames
 * (`event_resources` in src/ui.rs); `issue` is a family keyed by id, and
 * App reloads only the open drawer's entry on an `issue` frame.
 */
export const resources = {
  /** `GET /api/issues` — cards, derived status, job-bound agents. */
  issues: cache.resource("issues", () => readIssueCollection(null), issueCollectionOptions),
  /** Share the `issues` invalidation with the workspace catalog. */
  projectIssues: cache.family<string, IssueCard[]>(
    "issues",
    readIssueCollection,
    issueCollectionOptions,
  ),
  /** Caller-scoped personal projection, one view at a time; private-cache reset retires it with the session. */
  myWork: cache.resource<MyWorkList>("myWork", readMyWork, {
    isEmpty: (body) => body.issues.length === 0,
    discardOnError: unavailablePrivateRecord,
  }),
  /**
   * `GET /api/my-work/issues/<id>` — whether the peeked issue is still the
   * caller's, and its recorded handoff. The list holds one page, so the
   * peek's write guard asks the server instead of searching the page.
   */
  myWorkIssue: cache.family<string, MyWorkMembership>("myWorkIssue", (id) => api.myWorkIssue(id), {
    discardOnError: unavailablePrivateRecord,
  }),
  /** `GET /api/projects` — project config (key, prefix, repos). */
  projects: cache.resource<Project[]>("projects", () => api.projects().then((r) => r.projects), {
    isEmpty: (rows) => rows.length === 0,
  }),
  /** `GET /api/projects/<key>/policy` — the board's policy record. Native and
   *  hosted answer different shapes (CAD-2255), validated by policyContract. */
  projectPolicy: cache.family<string, unknown>("projectPolicy", (project) =>
    api.projectPolicy(project),
  ),
  /** `GET /api/projects/<key>/review-workflow` (AOS-823, hosted). */
  projectReviewWorkflow: cache.family<string, ProjectReviewWorkflowLookup>(
    "projectReviewWorkflow",
    (project) =>
      api.projectReviewWorkflow(project).catch((error: unknown) => {
        if (error instanceof ApiError && (error.status === 404 || error.status === 501)) {
          return { state: "unsupported", project };
        }
        throw error;
      }),
  ),
  /** `GET /api/agents` — agent rows, task bindings and `by_issue`. */
  agents: cache.resource<AgentsPayload>("agents", () => api.agents().then(normalizeAgentsPayload), {
    isEmpty: (p) => p.agents.length === 0,
  }),
  /**
   * `GET /api/overview` — slow (daemon probe + gh cache, ~30 s cold); fetched
   * while Home is on screen. Fresh for 30 s, so going back to Home repaints
   * the last payload instead of starting another slow request.
   */
  overview: cache.resource<Overview>("overview", () => api.overview(), {
    freshMs: 30_000,
    discardOnError: unavailablePrivateRecord,
  }),
  localAssignmentTodos,
  masterThread,
  /**
   * `GET /api/master/state` — the master's provider session chips and
   * in-flight turn (CAD-551). A daemon that predates the route fails the
   * fetch and the header falls back to the agents row. Home revalidates
   * it when `agents` moves and after a `masterCommand`.
   */
  masterState: cache.resource<MasterState>("master", () => api.masterState()),
  /** Hosted identity/status for one server-selected conversation, never Home's cached actor. */
  masterConversation: cache.family<string, MasterState>("masterConversation", (id) => api.masterState(id), {
    discardOnError: unavailablePrivateRecord,
  }),
  /** `GET /api/approvals/requests/:id` (`AOS-919`) — SWR cache so parallel prefetch shares cleanly. */
  approvalRequest: cache.family<string, HostedApprovalRequest>(
    "approvalRequest",
    (id) => fetchApprovalRequestResult(id),
    {
      freshMs: 15_000,
      discardOnError: unavailablePrivateRecord,
    },
  ),
  /** `GET /api/approvals/gate` (`CAD-1946` / `CAD-3141`) — SWR cache across tab switches and prefetches. */
  approvalGate: cache.family<string, HostedGateResourceResult>(
    "approvalGate",
    (key) => fetchHostedGateResult(parseApprovalGateKey(key)),
    {
      freshMs: 15_000,
      discardOnError: () => true,
    },
  ),
  /** `GET /api/issues/<id>` — one drawer's detail (and a plan card's epic). */
  issue: cache.family<string, IssueDetail>("issue", readIssueDetail, (id) => ({
    discardOnError: unavailablePrivateRecord,
    onDiscard: () => retirePersonalIssue(id),
  })),
  /** `GET /api/issues/<id>/history` — git-log timeline for the Activity tab. */
  issueHistory: cache.family<string, IssueHistoryEntry[]>(
    "issueHistory",
    (id) =>
      api.history(id, 40).then(
        (r) => r.history,
        (err) => {
          if (isHistoryUnsupportedError(err)) {
            return [];
          }
          throw err;
        },
      ),
    {
      isEmpty: (rows) => rows.length === 0,
      freshMs: 10_000,
      discardOnError: unavailablePrivateRecord,
    },
  ),
  /**
   * `GET /api/issues/<id>/lane` — live lane state. Not in `issue.md`, so
   * the focus poll and an agents stream frame invalidate it with the issue.
   */
  lane: cache.family("lane", (id: string) => api.lane(id)),
  /** `GET /api/milestones?project=` — one project's milestone roll-ups (CAD-432). */
  milestones: cache.family<string, MilestoneRow[]>(
    "milestones",
    (project) => api.milestones(project).then((r) => r.milestones),
    { isEmpty: (rows) => rows.length === 0 },
  ),
  /** `GET /api/projects/<key>/workflows` — the project's stored workflows (CAD-496). */
  workflows: cache.family<string, WorkflowRow[]>(
    "workflows",
    (project) => api.workflows(project).then((r) => r.workflows),
    { isEmpty: (rows) => rows.length === 0 },
  ),
  /**
   * `GET /api/apps` — every installed app across the projects (CAD-557).
   * One store for the whole list: the Apps home lists every legacy
   * project app (CAD-1607) and names each card's project.
   */
  apps: cache.resource<AppRow[]>("apps", () => api.apps().then((r) => r.apps), {
    isEmpty: (rows) => rows.length === 0,
  }),
  /**
   * `GET /api/apps/<project>/<name>` — one app's detail, keyed
   * `<project>/<name>` (app names are tag-shaped, so `/` never splits
   * inside one).
   */
  app: cache.family<string, AppDetail>("app", (key) => {
    const [project, name] = key.split("/");
    return api.app(project, name);
  }),
  /**
   * `GET /api/apps/<project>/<name>/runs` — the plans/epics proposed
   * from this app's workflows (CAD-563), keyed `<project>/<name>`.
   */
  appRuns: cache.family<string, AppRun[]>(
    "app_runs",
    (key) => {
      const [project, name] = key.split("/");
      return api.appRuns(project, name).then((r) => r.runs);
    },
    { isEmpty: (rows) => rows.length === 0 },
  ),
  /**
   * `GET /api/apps/<project>/<name>/outputs` — the outbox items this
   * app's runs produced and the sends awaiting release (CAD-563),
   * keyed `<project>/<name>`. Operator-only: the screen fetches it
   * only when the board proves the operator, so a viewer without the
   * read never sees the route's 403.
   */
  appOutputs: cache.family<string, AppOutputsPayload>(
    "app_outputs",
    (key) => {
      const [project, name] = key.split("/");
      return api.appOutputs(project, name);
    },
    { isEmpty: (p) => p.items.length === 0 && (p.pending ?? []).length === 0 },
  ),
  /**
   * `GET /api/outbox` — the `local` platform's published items (CAD-546).
   * Operator-only: on an unsigned board the fetch fails and the screen
   * shows its sign-in hint.
   */
  outbox: cache.resource<OutboxItem[]>("outbox", () => api.outbox().then((r) => r.items), {
    isEmpty: (rows) => rows.length === 0,
  }),
  /**
   * `GET /api/connection-providers` — every registered provider with
   * its reviewed descriptor (CAD-585). Operator-only: the Settings
   * Connections page fetches it only when the board proves the
   * operator.
   */
  connectionProviders: cache.resource<ConnectionProvider[]>(
    "connectionProviders",
    () =>
      api
        .connectionProviders()
        .then((r) => r.providers)
        .catch((error: unknown) => {
          // A tenant board does not carry the provider catalogue. That is a
          // known empty directory, not a transient read failure; other
          // failures stay failed so the catalogue can be retried.
          if (error instanceof ApiError && error.status === 501) return [];
          throw error;
        }),
    { isEmpty: (rows) => rows.length === 0 },
  ),
  /**
   * `GET /api/connections` — every exact provider account, metadata
   * only (CAD-585). Operator-only, like the providers read.
   */
  connections: cache.resource<Connection[]>("connections", () =>
    api.connections().then(projectConnectionsListPayload),
  ),
  /**
   * `GET /api/connections?view=summary` — lightweight hosted Connections index
   * snapshot (CAD-2968 / AOS-854), skipping full tool catalogs until a row opens.
   */
  connectionsSummary: cache.resource<Connection[]>(
    "connections-summary",
    () => readHostedConnectionsSummary().then(projectConnectionsListPayload),
    { freshMs: 15_000 },
  ),
  /** `GET /api/connections/<id>` — one connection's hydrated detail (CAD-2968). */
  connectionDetail: cache.family<string, Connection>(
    "connection-detail",
    (id) => api.connection(id).then((r) => r.connection),
    { discardOnError: unavailablePrivateRecord },
  ),
  /** One warm snapshot per board transport, still fenced to the private session. */
  smtpConnections: cache.family("smtp-connections",
    (board: "hosted" | "native") => board === "hosted" ? readHostedSmtpConnections() : api.connections(), {
      freshMs: 30_000,
      discardOnError: unavailablePrivateRecord,
    }),
  /**
   * Whether that list is partial, because the board couldn't reach the platform's
   * accounts. The list read sets it, so the two can't disagree and nothing reads twice.
   */
  connectionsPartial: cache.resource<{ partial: boolean }>("connections-partial", async () => ({
    partial: connectionsListPartial,
  })),
};

/** Only a full receipt can replace a scoped GET or feed a personal card. */
export function applyIssueReceipt(resp: WriteResp): boolean {
  const detail = resources.issue(resp.issue.id);
  if (resp.tracker_only || detail.get().discarded) {
    // Never overwrite a job-derived status or restore a retired record.
    // Only mounted consumers refetch; a ticket route doesn't wake the catalog.
    cache.invalidate(`issue:${resp.issue.id}`);
    cache.invalidate("issues");
    return false;
  }
  applyIssueCollectionChange({ type: "upsert", card: resp.card });
  detail.write(() => resp.issue);
  return true;
}

type IssueCollectionChange =
  | { type: "upsert"; card: IssueCard }
  | { type: "delete"; id: string };

/** Update loaded issue lists without waking an unused catalog. */
export function applyIssueCollectionChange(change: IssueCollectionChange): void {
  const id = "card" in change ? change.card.id : change.id;
  cache.forEachResource<IssueCard[]>("issues", (resource, project) => {
    const removes = change.type === "delete" ||
      ("card" in change && project !== null && change.card.project !== project);
    if (removes) {
      const pending = pendingIssueReads.get(project);
      // Subtract only the tombstone/moved row from a pre-event answer.
      // Unrelated frames cannot delay the first successful list.
      if (pending) (pending.omitted ??= new Set()).add(id);
    }
    const { data } = resource.get();
    if (data === null) {
      if (!removes && resource.observed()) void resource.invalidate();
      else if (project === null) resource.notifyWatchers(id);
      return;
    }
    const index = data.findIndex((card) => card.id === id);
    if (removes) {
      if (index !== -1) {
        const next = data.slice();
        next.splice(index, 1);
        resource.mutate(() => next);
      } else if (project === null) resource.notifyWatchers(id);
    } else if (index !== -1) {
      if (data[index] !== change.card) {
        const next = data.slice();
        next[index] = change.card;
        resource.mutate(() => next);
      }
    } else {
      resource.mutate((rows) => [...rows, change.card]);
      // Native and hosted lists use different tie orders. An appended row
      // is usable for display but not for ranking until the next list read.
      if (project === null) resource.markInvalid();
    }
  });
}

/** Roll back only the speculative row, never a newer authoritative observation. */
export function optimisticIssueStatus(card: IssueCard, status: IssueCard["status"]): () => void {
  const edits: { resource: Resource<IssueCard[]>; before: IssueCard; optimistic: IssueCard }[] = [];
  cache.forEachResource<IssueCard[]>("issues", (resource) => {
    const rows = resource.get().data;
    if (!rows) return;
    const index = rows.findIndex((row) => row.id === card.id);
    const before = rows[index];
    if (!before || before.project !== card.project || before.rev !== card.rev || before.status !== card.status) return;
    const optimistic = { ...before, status };
    const next = rows.slice();
    next[index] = optimistic;
    resource.mutate(() => next);
    edits.push({ resource, before, optimistic });
  });
  return () => {
    for (const { resource, before, optimistic } of edits) {
      const rows = resource.get().data;
      if (!rows) continue;
      const index = rows.indexOf(optimistic);
      if (index === -1) continue;
      const next = rows.slice();
      next[index] = before;
      resource.mutate(() => next);
    }
  };
}

/** Warm an issue detail store on hover/focus without disrupting loaded state. */
export function prefetchIssue(id: string): void {
  if (!id || !privateReadsAllowed()) return;
  const resource = resources.issue(id);
  const snap = resource.get();
  if (!snap.inFlight && (snap.asOf === null || snap.status === "stale" || Date.now() - snap.asOf >= 5_000)) {
    void resource.revalidate();
  }
}
