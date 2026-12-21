import type * as ReactModule from "react";
import type * as ClientModule from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type * as AppModule from "../src/App";
import type * as LocationModule from "../src/lib/useLocation";
import type * as ResourcesModule from "../src/lib/resources";
import type * as SessionModule from "../src/lib/privateSession";
import { assertCondition, assertEqual, createEventSignal, installHostedDom } from "./hostedDom.fixture";
import { streamFixture } from "./streamFixture";

declare function require<T>(name: string): T;

const win = installHostedDom("http://localhost/my-work", { stubMarkdown: true });
const React = require<typeof ReactModule>("react");
const { createRoot } = require<typeof ClientModule>("react-dom/client");
const { LocaleProvider } = require<typeof LocaleModule>("../src/lib/locale");
const App = require<typeof AppModule>("../src/App").default;
const { navigate } = require<typeof LocationModule>("../src/lib/useLocation");
const { applyIssueReceipt, applyIssueCollectionChange, cache, resources } = require<typeof ResourcesModule>("../src/lib/resources");
const { pausePrivateReads, allowPrivateReads } = require<typeof SessionModule>("../src/lib/privateSession");

const card = {
  id: "CAD-1", project: "cadence", title: "Catalog task", status: "doing", priority: "P2",
  created: "2026-10-11", rev: "fixture", status_source: "file", blocked: false, container: false,
  blocked_by: [], relates: [], refs: [], paths: [], tags: [], checks: { done: 0, total: 0 },
  counts: { comments: 0, artifacts: 0, refs: 0 }, work: { type: "task", type_source: "implicit", weight: 1 },
};
const catalog: string[] = [];
const blockers = JSON.parse(require<{ readFileSync(path: string, encoding: string): string }>("node:fs")
  .readFileSync("tests/fixtures/issue-blockers.contract.json", "utf8"));
let linked = blockers;
const movedTarget = createEventSignal();
let rejectDetail = false;
let holdSource = false;
let finishSource: ((value: Response) => void) | undefined;
const batchFlushed = createEventSignal();
const reconciled = createEventSignal();
let finishDetail: ((value: Response) => void) | undefined;
let finishLegacy: ((value: Response) => void) | undefined;
let detailReads = 0;
let targetReads = 0;
let refuseTarget = false;
const ticket = (id: string, project: string, blocked_by: unknown[] = []) => ({
  ...card, id, project, title: `Detail ${id}`, body: "Ticket description", path: "issue.md",
  frontmatter: {}, activity: [], comments: [], artifacts: [], notes_chain: [],
  links: { blocked_by, blocks: [], children: [], duplicates: [], relates: [] },
});
let personalTitle = "My task";
const archived = ["alpha", "beta"].map((key) => ({ key, prefix: key.toUpperCase(), components: [], repos: [], archived: true }));
// The test runtime supports withResolvers ahead of the UI's TypeScript lib.
const Deferred = Promise as unknown as {
  withResolvers<T>(): { promise: Promise<T>; resolve: (value: T) => void };
};
const beta = Deferred.withResolvers<Response>();
const lookup = JSON.parse(require<{ readFileSync(path: string, encoding: string): string }>("node:fs")
  .readFileSync("tests/fixtures/issue-search.contract.json", "utf8"));
const searches: string[] = [];
const late = Deferred.withResolvers<Response>();
const paused = Deferred.withResolvers<Response>();
let deleted = false;
let omitWorkspaceCard = false;
let workspaceReply: Promise<Response> | null = null;
let projectReply: Promise<Response> | null = null;
let delayedStream: Promise<Response> | null = null;
let holdBeta = true;
let hosted = false;
let healthReads = 0;
let stream: ReadableStreamDefaultController<Uint8Array>;
const json = (value: unknown) => Response.json(value);
globalThis.fetch = async (input, init) => {
  const url = new URL(String(input), "http://localhost");
  switch (url.pathname) {
    case "/api/meta": return json(hosted ? {
      hosted: true, signed_in: true, read_only: true, operator: true,
      session: {
        id: "scope", origin: "public", created: 1700000000, last_used: 1700000000,
        idle_expires_at: 4102444800, expires_at: 4102444800, user_agent: "test",
        user: { sub: "scope", handle: "scope", name: "Scope", email: "scope@example.test", role: "operator" },
      },
    } : { hosted: false, anonymous_reads: true, signed_in: false, read_only: true });
    case "/api/stream": return delayedStream ?? new Response(new ReadableStream<Uint8Array>({
      start(controller) { stream = controller; },
    }), { headers: { "Content-Type": "text/event-stream" } });
    case "/api/my-work": return json({
      owner: "operator", issues: [{ ...card, id: "CAD-2", title: personalTitle }], total: 1, next_cursor: null,
      counts: { active: 1, done: 0, dropped: 0, all: 1 }, status_counts: { doing: 1 }, projects: ["cadence"],
    });
    case "/api/issue-search": {
      const q = url.searchParams.get("q")!;
      searches.push(q);
      if (q === "OLD-1") return late.promise;
      if (q === "PAUSE-1") return paused.promise;
      if (q === "BAD-1") return json({ issues: [card] });
      if (q === "DENY-1") return Response.json({}, { status: 403 });
      if (q === "CAD-1") return Response.json({}, { status: 404 });
      if (q === "CAD — 1" && !omitWorkspaceCard) return json({
        issues: [{ id: card.id, project: card.project, title: card.title, status: card.status, container: false }],
        more: false, ambiguous: false,
      });
      if (q === lookup.query && !deleted) return json(lookup.response);
      return json({ issues: [], more: false, ambiguous: false });
    }
    case "/api/issues": {
      catalog.push(url.search);
      const project = url.searchParams.get("project");
      if (!project && workspaceReply) return workspaceReply;
      if (!project && omitWorkspaceCard) return json({ issues: [] });
      if (url.searchParams.has("archived")) {
        if (project === "beta" && holdBeta) return beta.promise;
        return json({ issues: [{ ...card, project, id: `${project?.toUpperCase()}-1`, title: `${project} task` }] });
      }
      return json({ issues: project && project !== card.project ? [] : [card] });
    }
    case "/api/issues/CAD-1": return Response.json({}, { status: 404 });
    case "/api/issues/CAD-23":
      if (++detailReads % 2 === 1) return new Promise<Response>((resolve) => { finishDetail = resolve; });
      const trailing = Deferred.withResolvers<Response>();
      finishDetail = trailing.resolve;
      reconciled.emit();
      return trailing.promise;
    case "/api/issues/LIVE-1":
      batchFlushed.emit();
      return Response.json({}, { status: 404 });
    case "/api/issues/CAD-22":
      if (holdSource) {
        const source = Deferred.withResolvers<Response>();
        finishSource = source.resolve;
        movedTarget.emit();
        return source.promise;
      }
      if (rejectDetail) {
        movedTarget.emit();
        return Response.json({ error: "unavailable" }, { status: 503 });
      }
      return json(ticket("CAD-22", "cadence", linked));
    case "/api/issues/ALPHA-7": return json(ticket("ALPHA-7", "alpha"));
    case "/api/issues/OPS-3":
      targetReads++;
      if (targetReads === 2) return new Promise<Response>((resolve) => { finishLegacy = resolve; });
      return refuseTarget ? Response.json({}, { status: 404 }) : json(ticket("OPS-3", "operations"));
    case "/api/issues/BETA-1":
    case "/api/issues/CAD-9":
    case "/api/issues/OTHER-1": return Response.json({ error: "offline" }, { status: 503 });
    case "/api/projects/cadence/timeline": return json({
      project: "cadence", recording_since: null, next_before: null,
      events: [{ id: "event", kind: "created", ticket: "CAD-9", title: "Timeline work", at: "2026-10-11T00:00:00Z" }],
    });
    case "/api/projects/beta/lifecycle": return json({ project: "beta", archived: true, blockers: [], revision: 1 });
    case "/api/threads/master": return json({ thread: null, entries: [], more_before: false });
    case "/api/overview": return json({ needs_me: [], projects: [], drift: {}, github: { state: "ok" }, daemon: { reachable: true } });
    case "/api/apps": return json({ apps: [] });
    case "/api/apps/cadence/news": return json({
      project: "cadence", name: "news", title: "News", approved: true, approval: "approved",
      team: {}, connections: [], workflows: [],
    });
    case "/api/apps/cadence/news/runs": return json({ runs: [{
      epic: "CAD-8", title: "News run", status: "doing", workflow: "news/write",
      plan: { state: "approved", tickets: [{ id: "CAD-7", title: "Draft", status: "doing" }],
        progress: { done_weight: 0, total_weight: 1, ratio: 0, counts: {} } },
    }] });
    case "/api/issues/CAD-8": return Response.json({ error: "offline" }, { status: 503 });
    case "/api/app-installations": return json([]);
    case "/api/app-requests": return json({ requests: [] });
    case "/api/app-home": return json({ installations: [] });
    case "/api/app-favorites": return json({ owner: "operator", favorites: [], is_default: false });
    case "/api/app-catalog": return json({ catalog: [] });
    case "/api/settings/agents": return json({
      read_only: true, revision: "1", catalogs: {}, observations: { harnesses: {}, models: {}, profiles: {} },
      config: { harnesses: [], providers: [], models: [], profiles: [], pins: [], scope: {}, roleDefaults: {} },
    });
    case "/api/projects/cadence/review-workflow": return json({
      project: "cadence", state: "not_stored", revision: null, repos: [], delivery: null,
      assigned_reviews: null, review_workflow: null, profiles: [], my_role: "workspace_owner", can_manage: true,
    });
    case "/api/projects/cadence/lifecycle": return json({
      project: "cadence", archive_capability: "cad2255.project-archive.v1", archived: false, blockers: [], revision: 1,
    });
    case "/api/wiki/ls": return json({ path: "", kind: "dir", entries: [] });
    case "/api/milestones": return json({ milestones: [] });
    case "/api/projects": return projectReply ?? json({ projects: url.searchParams.has("archived")
      ? archived : [{ key: "cadence", prefix: "CAD", components: [], repos: [] }] });
    case "/api/agents": return json({ agents: [], by_issue: {}, daemon: "reachable" });
    case "/api/health": healthReads++; return json({ daemon: "reachable" });
    case "/api/update/banner": return json(null);
    default: return url.pathname.endsWith("/stream") ? streamFixture(url.pathname, undefined, init?.signal) : json({});
  }
};

async function run() {
  const root = createRoot(document.body.appendChild(document.createElement("div")));
  const click = async (selector: string) => {
    const button = document.querySelector<HTMLElement>(selector);
    assertCondition(button, `missing ${selector}`);
    await React.act(async () => button.click());
  };
  const typeQuery = (query: string) => React.act(async () => {
    const input = document.querySelector<HTMLInputElement>("#header-search-dialog input");
    assertCondition(input, "search dialog open");
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const result = () => document.querySelector("#header-search-results")?.textContent ?? "";
  const expectQueue = () => assertEqual(document.querySelector(".my-work-title")?.textContent, personalTitle, "personal queue");
  try {
    await React.act(async () => root.render(React.createElement(LocaleProvider, null, React.createElement(App))));
    expectQueue();
    personalTitle = "Refreshed task";
    await click('[aria-label="Refresh board"]');
    expectQueue();
    assertEqual(catalog.length, 0, "boot and refresh need only the personal queue");

    await click(".header-search-icon");
    await typeQuery("  ");
    await React.act(async () => cache.invalidate("issues"));
    assertEqual(searches.length + catalog.length, 0, "blank search never reads issues");
    await typeQuery("OLD-1");
    await typeQuery(lookup.query);
    assertCondition(result().includes("CAD-42 Verify ticket"), "bounded result appears without a catalog");
    await React.act(async () => late.resolve(json({ issues: [card], more: false, ambiguous: false })));
    assertCondition(!result().includes(card.title), "late replies cannot replace current matches");
    await React.act(async () => cache.invalidate("issues"));
    assertEqual(searches.join(","), "OLD-1,cad42,cad42", "invalidation refreshes only the current query");
    deleted = true;
    await React.act(async () => applyIssueCollectionChange({ type: "delete", id: "CAD-42" }));
    assertCondition(result().includes("No issues match"), "live deletion removes the hit without a list read");
    deleted = false;
    const scopeRead = Deferred.withResolvers<Response>();
    projectReply = scopeRead.promise;
    const nextLookup = createEventSignal();
    const beforeFrame = searches.length;
    const unwatch = resources.issues.watch(() => {
      if (!resources.issues.batchPending) nextLookup.emit();
    });
    await React.act(async () => {
      stream.enqueue(new TextEncoder().encode('event: issues\ndata: {"resources":["issues","projects"]}\n\n'));
    });
    assertEqual(searches.length, beforeFrame, "issue invalidation defers replacement until the batch");
    await nextLookup.wait(React.act, "hosted issue batch flushed");
    unwatch();
    assertEqual(searches.length, beforeFrame + 1, "one replacement lookup for a hosted issue batch");
    assertCondition(result().includes("Verify ticket"), "the refreshed match remains selectable");
    assertCondition(resources.projects.get().inFlight, "a direct lookup did not wait for the projects response");
    projectReply = null;
    await React.act(async () => scopeRead.resolve(json({ projects: resources.projects.get().data })));
    assertEqual(searches.length, beforeFrame + 1, "combined scope settlement does not repeat search");
    const oldProjects = resources.projects.get().data!;
    const removedScope = Deferred.withResolvers<Response>();
    projectReply = removedScope.promise;
    const removalFlushed = createEventSignal();
    const stopRemoval = resources.issues.watch(() => {
      if (!resources.issues.batchPending) removalFlushed.emit();
    });
    await React.act(async () => {
      stream.enqueue(new TextEncoder().encode('event: issues\ndata: {"resources":["issues","projects"]}\n\n'));
    });
    await removalFlushed.wait(React.act, "removal batch flushed");
    stopRemoval();
    assertCondition(result().includes("Verify ticket"), "match arrived before the contradictory scope");
    deleted = true;
    projectReply = null;
    await React.act(async () => removedScope.resolve(json({ projects: [] })));
    assertCondition(result().includes("No issues match"), "a later combined scope contraction retires the hit");
    deleted = false;
    await React.act(async () => resources.projects.write(() => oldProjects));
    for (const query of ["DENY-1", "BAD-1", "x".repeat(257)]) {
      await typeQuery(query);
      assertCondition(result().includes("Issues could not load."), "refused and malformed searches fail closed");
    }
    assertEqual(catalog.length, 0, "search errors do not fetch a broader list");
    await typeQuery("CAD-1");
    assertCondition(result().includes(card.title), "a board missing search can still use its workspace catalog");
    assertEqual(catalog[0], "", "legacy fallback is workspace-wide");
    await typeQuery("");
    await click(".header-search-scrim");
    await React.act(async () => cache.invalidate("issues"));
    assertEqual(catalog.length, 1, "closing search releases the legacy subscription");
    personalTitle = "Live task";
    await React.act(async () => {
      stream.enqueue(new TextEncoder().encode('event: hello\ndata: {"entities":true}\n\nevent: issue\ndata: {"op":"delete","id":"CAD-1"}\n\n'));
    });
    expectQueue();
    await click('[aria-label="Refresh board"]');
    assertEqual(catalog.length, 1, "a closed search does not require a catalog read");

    await React.act(async () => navigate("/projects/cadence/issues"));
    assertEqual(catalog.at(-1), "?project=cadence", "project navigation fetches its own list");
    await click(".header-search-icon");
    await typeQuery(lookup.query);
    assertCondition(result().includes("Verify ticket"), "the project list is not a workspace catalog");
    await click(".header-search-scrim");
    await React.act(async () => navigate("/my-work"));
    await React.act(async () => navigate("/projects"));
    assertEqual(catalog.length, 3, "only the project and workspace destinations needed another list");
    assertEqual(catalog.at(-1), "", "the workspace list resumes on leaving My Work");
    const before = searches.length + catalog.length;
    await click(".header-search-icon");
    await typeQuery("CAD — 1");
    assertCondition(result().includes(card.title), "a normalized ID matches the mounted workspace catalog");
    assertEqual(searches.length + catalog.length, before, "warm search needs neither endpoint");

    const pendingCatalog = Deferred.withResolvers<Response>();
    workspaceReply = pendingCatalog.promise;
    await React.act(async () => { void resources.issues.refresh(); });
    await typeQuery(lookup.query);
    assertCondition(result().includes("Verify ticket"), "a pending list does not block bounded search");
    workspaceReply = null;
    const beforeSettlement = searches.length;
    await React.act(async () => pendingCatalog.resolve(json({ issues: [card] })));
    assertEqual(searches.length, beforeSettlement, "a superseded list must not repeat a completed lookup");
    assertCondition(result().includes("Verify ticket"), "a late list cannot overwrite newer bounded results");
    await typeQuery("");
    await React.act(async () => resources.issues.refresh());
    await typeQuery(lookup.query);
    assertCondition(result().includes("No issues match"), "the next settled workspace read can be reused");

    workspaceReply = Promise.resolve(Response.json({}, { status: 503 }));
    await React.act(async () => resources.issues.refresh());
    workspaceReply = null;
    assertCondition(result().includes("Verify ticket"), "stale list cannot hide a newer remote hit");
    deleted = true;
    await React.act(async () => applyIssueCollectionChange({ type: "delete", id: "CAD-42" }));
    assertCondition(result().includes("No issues match"), "a tombstone outside the stale list retires the remote hit");
    deleted = false;
    const beforeRetry = catalog.length;
    await typeQuery("CAD-1");
    assertCondition(result().includes(card.title), "legacy fallback retries an earlier failed list");
    assertEqual(catalog.length, beforeRetry + 1, "one retry on entry to legacy mode");
    await typeQuery("");
    await typeQuery(lookup.query);
    const firstCard = resources.issues.get().data![0];
    await React.act(async () => applyIssueCollectionChange({
      type: "upsert", card: { ...firstCard, id: "AA-1", title: "Unordered addition" },
    }));
    assertCondition(result().includes("Verify ticket"), "an appended card cannot establish workspace rank order");
    await typeQuery("");
    await React.act(async () => resources.issues.refresh());

    const projects = resources.projects.get().data!;
    const readsBeforeMetadata = catalog.length;
    await React.act(async () => resources.projects.write(() => projects.slice()));
    assertEqual(catalog.length, readsBeforeMetadata, "unchanged membership avoids a full list read");
    await typeQuery("CAD — 1");
    omitWorkspaceCard = true;
    await React.act(async () => resources.projects.refreshUsing(async () => { throw new Error("projects unavailable"); }));
    assertCondition(!result().includes(card.title), "failed project reconciliation withdraws cached hits");
    await typeQuery("");
    await React.act(async () => {
      omitWorkspaceCard = false;
      await resources.issues.refresh();
      omitWorkspaceCard = true;
    });
    await typeQuery("CAD — 1");
    assertCondition(result().includes(card.title), "list settled before project scope");
    await React.act(async () => resources.projects.write(() => []));
    assertCondition(!result().includes(card.title), "a project-only archive retires its search results");
    omitWorkspaceCard = false;
    await React.act(async () => resources.projects.refreshUsing(async () => { throw new Error("scope offline"); }));
    omitWorkspaceCard = true;
    await React.act(async () => resources.issues.refresh());
    omitWorkspaceCard = false;
    await React.act(async () => resources.projects.write(() => projects));
    assertCondition(result().includes(card.title), "restore after a failed scope replaces the empty catalog");
    omitWorkspaceCard = true;
    await React.act(async () => resources.issue(card.id).refresh());
    assertCondition(!result().includes(card.title), "a detail refusal retires the warm search card");
    omitWorkspaceCard = false;
    await typeQuery("");
    await click(".header-search-scrim");

    const go = (path: string) => React.act(async () => navigate(path));
    catalog.length = 0;
    for (const path of ["/", "/settings", "/wiki", "/apps", "/projects/cadence/timeline",
      "/projects/cadence/settings?tab=team", "/projects?archived=1"]) {
      await go(path);
      await click('[aria-label="Refresh board"]');
      await React.act(async () => cache.invalidate("issues"));
      assertEqual(catalog.length, 0, `${path} releases the list even on refresh and invalidation`);
      assertCondition(!document.body.textContent?.includes("Something went wrong"), `${path} rendered without a route error`);
    }

    await go("/");
    assertCondition(document.querySelector("[data-chat-scroll]"), "Home mounted without the catalog");
    await click(".header-search-icon");
    await click('[aria-label="Refresh board"]');
    assertEqual(catalog.length, 0, "Home refresh does not activate a blank search");
    await typeQuery(lookup.query);
    const beforeRefresh = searches.length;
    await click('[aria-label="Refresh board"]');
    assertEqual(searches.length, beforeRefresh + 1, "Home refresh follows the active query");
    await click(".header-search-scrim");
    await click('[aria-label="Refresh board"]');
    assertEqual(searches.length, beforeRefresh + 1, "Home stops refreshing after search closes");
    assertEqual(catalog.length, 0, "Home never needed the catalog");

    await go("/projects/cadence");
    assertEqual(catalog.at(-1), "?project=cadence", "a project summary reads only its own work");
    assertCondition(document.querySelector(".project-focus-title")?.textContent === card.title, "project summary shows the ticket");
    await go("/projects/cadence?issue=OTHER-1");
    assertCondition(document.body.textContent?.includes("Could not load this item"), "cross-project detail failed");
    assertCondition(!document.querySelector('a[href="/projects/cadence/issues/OTHER-1"]'), "unrelated project cannot supply the issue link");
    await go("/projects/cadence/settings?tab=team");
    catalog.length = 0;
    await go("/projects/cadence/settings?tab=review");
    assertEqual(catalog.join(","), "?project=cadence", "native Review falls back to General and resumes project reads");
    await go("/projects/cadence/settings");
    catalog.length = 0;
    await click('[aria-label="Refresh board"]');
    assertEqual(catalog.join(","), "?project=cadence", "refresh loads only the project's archive counts");
    assertCondition(document.body.textContent?.includes("1 open issues remain"), "the archive warning counts active tickets");
    await go("/projects");
    assertEqual(catalog.at(-1), "", "the workspace summary restores all projects");

    catalog.length = 0;
    await go("/apps/cadence/news");
    await click('[data-run="CAD-8"] button');
    assertCondition(document.querySelector('a[href="/projects/cadence/issues/CAD-8"]'), "failed app run detail uses its installation project");
    assertEqual(catalog.length, 0, "app run navigation needs no issue list");

    await go("/projects/alpha");
    const focus = () => document.querySelector(".project-focus-title")?.textContent;
    assertEqual(focus(), "alpha task", "archived project A loaded");
    catalog.length = 0;
    await go("/projects/beta/timeline");
    assertEqual(catalog.length, 0, "archived timeline defers the list");
    await go("/projects/beta");
    assertCondition(catalog.includes("?project=beta&archived=1") && !focus(), "delayed B cannot show the prior archive");
    await React.act(async () => beta.resolve(Response.json({ error: "offline" }, { status: 503 })));
    assertCondition(document.body.textContent?.includes("Project work could not be loaded"), "B shows its own failure");
    holdBeta = false;
    await click('[role="alert"] button');
    assertEqual(focus(), "beta task", "retry loads B's work");
    await click(".project-focus-title");
    assertCondition(document.querySelector('a[href="/projects/beta/issues/BETA-1"]'), "failed archived detail uses the selected card");
    catalog.length = 0;
    await go("/projects/beta/settings");
    await click('[aria-label="Refresh board"]');
    await React.act(async () => cache.invalidate("issues"));
    assertEqual(catalog.length, 0, "restore-only settings need no list");

    await go("/projects/alpha/issues/ALPHA-7");
    assertCondition(document.body.textContent?.includes("Detail ALPHA-7"), "archived ticket loads by ID");
    assertEqual(catalog.length, 0, "archive detail needs no list");
    await go("/projects/cadence/issues/CAD-22");
    const destination = "/projects/operations/issues/OPS-3";
    assertCondition(document.querySelector(`a[href="${destination}"]`), "detail supplies the cross-project href");
    assertCondition(document.body.textContent?.includes("GHOST-9"), "missing blocker is identified");
    assertCondition(!Array.from(document.querySelectorAll("a,button")).some((el) => el.textContent === "GHOST-9"), "missing blocker is inert");
    const moveTarget = async (project: string) => {
      linked = [{ ...blockers[0], project }];
      await React.act(async () => {
        const moved = { ...card, id: "OPS-3", project };
        const event = JSON.stringify({ op: "upsert", id: moved.id, issue: moved });
        stream.enqueue(new TextEncoder().encode(`event: issue\ndata: ${event}\n\n`));
      });
    };
    await React.act(async () => {
      stream.enqueue(new TextEncoder().encode('event: hello\ndata: {"entities":true}\n\n'));
    });
    holdSource = true;
    await moveTarget("reassigned");
    const unresolved = () => Array.from(document.querySelectorAll("button")).some((el) => el.textContent === "OPS-3");
    assertCondition(unresolved() && !document.querySelector(`a[href="${destination}"]`), "move retires href before the batch");
    await movedTarget.wait(React.act, "a target-only live frame refreshes the source");
    assertCondition(unresolved(), "pending source read cannot restore the old href");
    const settleSource = async () => {
      const finish = finishSource;
      assertCondition(finish, "source revalidation started");
      finishSource = undefined;
      await React.act(async () => finish(json(ticket("CAD-22", "cadence", linked))));
    };
    await settleSource();
    assertCondition(document.querySelector('a[href="/projects/reassigned/issues/OPS-3"]'), "live detail replaces the link");

    await go("/projects/alpha/issues/ALPHA-7");
    const unsubscribe = resources.issue("LIVE-1").subscribe(() => {});
    try {
      await moveTarget("relocated");
      await React.act(async () => {
        stream.enqueue(new TextEncoder().encode('event: issue\ndata: {"op":"delete","id":"LIVE-1"}\n\n'));
      });
      await batchFlushed.wait(React.act, "move batch flushed while source is off screen");
      assertCondition(!finishSource, "retiring a cached href does not fetch a hidden source");
    } finally {
      unsubscribe();
    }
    await go("/projects/cadence/issues/CAD-22");
    await movedTarget.wait(React.act, "returning to the cached source starts its own revalidation");
    assertCondition(unresolved() && !document.querySelector('a[href="/projects/reassigned/issues/OPS-3"]'), "Back cannot expose a moved target during revalidation");
    await settleSource();
    holdSource = false;
    assertCondition(document.querySelector('a[href="/projects/relocated/issues/OPS-3"]'), "returned detail restores the authoritative URL");
    rejectDetail = true;
    await moveTarget("operations");
    await movedTarget.wait(React.act, "failed detail refresh finishes");
    assertCondition(!document.querySelector('a[href="/projects/relocated/issues/OPS-3"]'), "failed revalidation retires the old project URL");
    assertCondition(Array.from(document.querySelectorAll("button")).some((el) => el.textContent === "OPS-3"), "stale relation requires a fresh ID lookup");
    rejectDetail = false;
    await click('[aria-label="Refresh board"]');
    assertCondition(document.querySelector(`a[href="${destination}"]`), "recovered detail replaces the link");
    linked = [{ ...blockers[0], project: undefined }];
    await click('[aria-label="Refresh board"]');
    assertEqual(targetReads, 0, "legacy links are not prefetched");
    const legacy = Array.from(document.querySelectorAll("button")).find((el) => el.textContent === "OPS-3");
    assertCondition(legacy, "unresolved target has a button instead of a guessed href");
    refuseTarget = true;
    await React.act(async () => legacy.click());
    assertEqual(win.location.pathname, "/projects/cadence/issues/CAD-22", "unavailable target cannot redirect");
    refuseTarget = false;
    await React.act(async () => legacy.click());
    assertCondition(finishLegacy, "legacy lookup is pending");
    const deletion = (id: string) => `event: issue\ndata: ${JSON.stringify({ op: "delete", id })}\n\n`;
    const flushDeletion = async (id: string) => {
      // Observe a second affected ticket as a deterministic batch barrier.
      const release = resources.issue("LIVE-1").subscribe(() => {});
      try {
        await React.act(async () => {
          stream.enqueue(new TextEncoder().encode(deletion(id) + deletion("LIVE-1")));
        });
        await batchFlushed.wait(React.act, "target deletion flushed before the response");
      } finally {
        release();
      }
    };
    await flushDeletion("OPS-3");
    await React.act(async () => finishLegacy!(json(ticket("OPS-3", "old"))));
    assertEqual(win.location.pathname, "/projects/cadence/issues/CAD-22", "deleted target's late lookup cannot redirect");
    const retry = Array.from(document.querySelectorAll("button")).find((el) => el.textContent === "OPS-3");
    assertCondition(retry, "legacy link remains retryable");
    await React.act(async () => retry.click());
    assertEqual(win.location.pathname, destination, "retry opens the target's authoritative project");
    assertEqual(catalog.length, 0, "detail, live, refresh and legacy navigation never load a list");
    linked = blockers;

    for (const phase of ["cold", "warm"]) {
      const before = detailReads;
      if (phase === "cold") await go("/projects/cadence/issues/CAD-23");
      else await click('[aria-label="Refresh board"]');
      assertEqual(detailReads, before + 1, `${phase} detail request started`);
      await flushDeletion("GONE-1");
      await React.act(async () => {
        const stale = [{ id: "GONE-1", project: "old", missing: false }];
        finishDetail!(json(ticket("CAD-23", "cadence", stale)));
      });
      await reconciled.wait(React.act, `${phase} source reconciles after stale detail`);
      assertEqual(detailReads, before + 2, `one trailing read closes the ${phase} gap`);
      assertCondition(!document.querySelector('a[href="/projects/old/issues/GONE-1"]'), "late GET cannot expose a deleted target while reconciling");
      await React.act(async () => finishDetail!(json(ticket("CAD-23", "cadence", []))));
      assertEqual(catalog.length, 0, "reconciliation needs no list");
    }

    await go("/projects/cadence/issues/CAD-22");
    const source = resources.issue("CAD-22");
    const prior = source.get().data;
    assertCondition(prior, "loaded source is available");
    const verified = { ...prior, status: "doing" as const, status_source: "job" as const };
    holdSource = true;
    await React.act(async () => {
      source.write(() => verified);
      const receipt = { ...prior, status: "backlog" as const, status_source: "file" as const };
      applyIssueReceipt({ issue: receipt, card: { ...receipt, counts: card.counts }, tracker_only: true });
    });
    await movedTarget.wait(React.act, "member write revalidates scoped job state without a stream event");
    assertEqual(source.get().data?.status_source, "job", "partial receipt cannot remove a derived status lock");
    await React.act(async () => finishSource!(json({ ...verified, priority: "P1" })));
    holdSource = false;
    assertEqual(source.get().data?.priority, "P1", "fresh scoped detail reflects the edit");
    assertEqual(catalog.length, 0, "member writes do not wake an unused catalog");
    await moveTarget("reassigned");
    await React.act(async () => source.write(() => ({ ...prior })));
    assertCondition(unresolved() && !document.querySelector(`a[href="${destination}"]`), "late source write cannot restore an old target URL");
    await click('[aria-label="Refresh board"]');
    holdSource = true;
    await click('[aria-label="Refresh board"]');
    await movedTarget.wait(React.act, "source access check is pending");
    await go("/projects/alpha/issues/ALPHA-7");
    await moveTarget("operations");
    await React.act(async () => finishSource!(Response.json({}, { status: 403 })));
    assertCondition(source.get().discarded && !source.get().data, "neighbor move cannot mask an off-screen access refusal");
    holdSource = false;
    await React.act(async () => root.render(null));
    resources.projects.reset();
    const coldList = Deferred.withResolvers<Response>();
    const coldStream = Deferred.withResolvers<Response>();
    delayedStream = coldStream.promise;
    workspaceReply = coldList.promise;
    await go("/projects");
    await React.act(async () => root.render(React.createElement(LocaleProvider, null, React.createElement(App))));
    assertCondition(resources.projects.get().data && resources.issues.get().inFlight, "projects arrived first");
    workspaceReply = null;
    await React.act(async () => coldList.resolve(json({ issues: [card] })));
    omitWorkspaceCard = true;
    await click(".header-search-icon");
    await typeQuery("CAD — 1");
    if (resources.issues.batchPending) {
      const timeout = createEventSignal();
      const stopTimer = resources.issues.watch(() => {
        if (!resources.issues.batchPending) timeout.emit();
      });
      await timeout.wait(React.act, "catalog boot handshake timed out");
      stopTimer();
    }
    assertCondition(result().includes("No issues match"), "pre-subscription list cannot restore a removed ticket");
    await typeQuery("");
    delayedStream = null;
    await React.act(async () => coldStream.resolve(new Response(new ReadableStream<Uint8Array>({
      start(controller) { stream = controller; },
    }), { headers: { "Content-Type": "text/event-stream" } })));
    omitWorkspaceCard = false;
    await React.act(async () => resources.issues.refresh());
    const reads = searches.length + catalog.length;
    await typeQuery("CAD — 1");
    assertCondition(result().includes(card.title), "post-subscription list is reusable");
    assertEqual(searches.length + catalog.length, reads, "no extra reads with a covered catalog");
    const scopeSettled = createEventSignal();
    const unwatchScope = resources.issues.watch(() => {
      if (!resources.issues.batchPending) scopeSettled.emit();
    });
    await React.act(async () => {
      stream.enqueue(new TextEncoder().encode('event: aggregates\ndata: {"resources":["projects"]}\n\n'));
    });
    assertCondition(!result().includes(card.title), "project-only signal retires the target before batch flush");
    await scopeSettled.wait(React.act, "scope comparison settled");
    unwatchScope();
    assertCondition(result().includes(card.title), "unchanged scope restores the matching catalog");
    assertEqual(searches.length + catalog.length, reads, "metadata-only batch never reads tickets");
    await typeQuery("");
    const combined = createEventSignal();
    const stopCombined = resources.issues.watch(() => {
      if (!resources.issues.batchPending) combined.emit();
    });
    const beforeRegistration = catalog.length;
    projectReply = Promise.resolve(json({ projects: [...projects, { key: "new", prefix: "NEW", components: [], repos: [] }] }));
    await React.act(async () => {
      stream.enqueue(new TextEncoder().encode('event: issues\ndata: {"resources":["issues","projects"]}\n\n'));
    });
    await combined.wait(React.act, "combined registration flushed");
    stopCombined();
    projectReply = null;
    assertEqual(catalog.length, beforeRegistration + 1, "project registration reuses the batch list refresh");
    await React.act(async () => resources.issues.markInvalid());
    await typeQuery("CAD-1");
    assertCondition(result().includes(card.title), "legacy search populated before disconnect");
    omitWorkspaceCard = true;
    await React.act(async () => stream.close());
    assertCondition(result().includes("No issues match"), "legacy search retires rows on stream loss");
    omitWorkspaceCard = false;
    await React.act(async () => root.render(null));
    catalog.length = 0;
    const firstOpen = Deferred.withResolvers<Response>();
    delayedStream = firstOpen.promise;
    await go("/my-work");
    await React.act(async () => root.render(React.createElement(LocaleProvider, null, React.createElement(App))));
    await click(".header-search-icon");
    await typeQuery(lookup.query);
    if (resources.issues.batchPending) {
      const directReady = createEventSignal();
      const stopDirect = resources.issues.watch(() => {
        if (!resources.issues.batchPending) directReady.emit();
      });
      await directReady.wait(React.act, "lookup available without a live feed");
      stopDirect();
    }
    assertCondition(result().includes("Verify ticket"), "direct hit before subscription");
    deleted = true;
    delayedStream = null;
    await React.act(async () => firstOpen.resolve(new Response(new ReadableStream<Uint8Array>({
      start(controller) { stream = controller; },
    }), { headers: { "Content-Type": "text/event-stream" } })));
    assertCondition(result().includes("No issues match"), "first stream baseline retires pre-subscription hits");
    deleted = false;
    await React.act(async () => root.render(null));
    hosted = true;
    await go("/projects/cadence/timeline");
    await React.act(async () => root.render(React.createElement(LocaleProvider, null, React.createElement(App))));
    await click(".tl-what button");
    assertCondition(document.querySelector('a[href="/projects/cadence/issues/CAD-9"]'), "failed timeline detail uses its opener");
    await React.act(async () => {
      stream.enqueue(new TextEncoder().encode('event: hello\ndata: {"entities":true,"degraded":["issues"]}\n\n'));
    });
    for (const [path, label] of [
      ["/projects/cadence/settings?tab=review", "Review & Delivery"],
      ["/projects/cadence/milestones", "Milestones are not available here"],
      ["/threads", "Channels are not available here"],
    ]) {
      await go(path);
      // A degraded stream requires focus recovery even on signed-in boards.
      const before = healthReads;
      await React.act(async () => { window.dispatchEvent(new Event("focus")); });
      assertCondition(healthReads > before, `${path} recovered the workspace on focus`);
      await React.act(async () => cache.invalidate("issues"));
      assertEqual(catalog.length, 0, `${path} on a hosted board without milestones or channels needs no list`);
      assertCondition(document.body.textContent?.includes(label), `${path} renders ${label}`);
    }
    await click(".header-search-icon");
    await typeQuery(lookup.query);
    assertCondition(result().includes("Verify ticket"), "remote hit before stream loss");
    deleted = true;
    await React.act(async () => stream.close());
    assertCondition(result().includes("No issues match"), "stream loss rechecks active search before reconnect");
    deleted = false;
    // Pausing private reads also retires the live stream. Exercise revocation last.
    await typeQuery("PAUSE-1");
    assertEqual(searches.at(-1), "PAUSE-1", "private search is in flight");
    await React.act(async () => pausePrivateReads());
    await React.act(async () => paused.resolve(json(lookup.response)));
    assertCondition(!result().includes("Verify ticket"), "revoked reads cannot restore private results");
    await React.act(async () => allowPrivateReads());
  } finally {
    await React.act(async () => root.unmount());
    await win.happyDOM.close();
  }
}

void run().catch((error) => { console.error(error); throw error; });
