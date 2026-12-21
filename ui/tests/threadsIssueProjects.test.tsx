import { assertCondition, assertEqual, installHostedDom } from "./hostedDom.fixture";
import type { IssueCard } from "../src/lib/types";

declare function require<T>(name: string): T;
installHostedDom("http://localhost/threads");
const React = require<typeof import("react")>("react");
const { createRoot } = require<typeof import("react-dom/client")>("react-dom/client");
const { resources, applyIssueCollectionChange } = require<typeof import("../src/lib/resources")>("../src/lib/resources");
const { ObserveIssue } = require<typeof import("../src/ui/IssueReference")>("../src/ui/IssueReference");
const { EntryRow } = require<typeof import("../src/features/threads/ThreadsTimelineRows")>("../src/features/threads/ThreadsTimelineRows");
const { OpenWorkItem } = require<typeof import("../src/features/threads/IssueRefLink")>("../src/features/threads/IssueRefLink");
const { useThreadIssueProjects } = require<typeof import("../src/features/threads/useThreadIssueProjects")>("../src/features/threads/useThreadIssueProjects");
const { useIssueSearch } = require<typeof import("../src/features/issues/useIssueSearch")>("../src/features/issues/useIssueSearch");
const { LiveUpdates } = require<typeof import("../src/lib/liveUpdates")>("../src/lib/liveUpdates");
const { NavigationProvider } = require<typeof import("../screen-ui/src/navigation")>("../screen-ui/src/navigation");
const { hostNavigation } = require<typeof import("../src/ui/hostNavigation")>("../src/ui/hostNavigation");

const batches: string[][] = [];
let workspace: Pick<IssueCard, "id" | "project">[] = [{ id: "CAD-1", project: "cached" }];
let response: (ids: string[]) => Promise<Response> = async (ids) => Response.json({
  issues: ids.filter((id) => id !== "SEC-1").map((id) => ({ id, project: "cad" })),
});
globalThis.fetch = async (path) => {
  const url = new URL(String(path), location.href);
  if (url.pathname === "/api/issue-search") {
    searches++;
    return Response.json({ issues: [], more: false, ambiguous: false });
  }
  if (url.pathname === "/api/issues") {
    lists++;
    return pendingList ?? Response.json({ issues: workspace });
  }
  assertEqual(url.pathname, "/api/issue-projects", "only scoped reads");
  const ids = url.searchParams.getAll("id");
  batches.push(ids);
  return response(ids);
};
let lists = 0;
let searches = 0;
let pendingList: Promise<Response> | null = null;
const catalog = resources.issues;
const opened: string[] = [];
let destination: string | null = null;
function reportTarget(target: Pick<IssueCard, "id" | "project"> | null) {
  destination = target ? `${target.project}/${target.id}` : null;
}
function Conversation({ text, refs, query, drawerId }: { text: string; refs: string[]; query: string; drawerId?: string }) {
  const { observe, issueProjects } = useThreadIssueProjects(catalog, drawerId, reportTarget);
  const { result } = useIssueSearch(catalog, query);
  return (
    <NavigationProvider adapter={hostNavigation}>
      <output>{result.issues[0]?.id}</output>
      <OpenWorkItem.Provider value={(id) => opened.push(id)}>
        <ObserveIssue.Provider value={observe}>
          <EntryRow issueProjects={issueProjects} entry={{ seq: 1, role: "agent", kind: "message", text,
            payload: { refs: refs.map((id) => ({ kind: "issue", id })) } }} />
        </ObserveIssue.Provider>
      </OpenWorkItem.Provider>
    </NavigationProvider>
  );
}

async function run() {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const render = (text: string, refs: string[] = [], query = "", drawerId?: string) =>
    React.act(async () => root.render(<Conversation text={text} refs={refs} query={query} drawerId={drawerId} />));
  const link = () => host.querySelector("a.threads-ref")?.getAttribute("href");
  const button = () => host.querySelector<HTMLButtonElement>("button.lnk");
  await render("`CODE-8` and [URL-9](https://example.org)");
  assertEqual(batches.length + lists, 0, "code and existing links have no lookup");
  await render("CAD-1 SEC-1 [other](issue:OPS-2)", ["CAD-1", "BAD-0", "invalid"]);
  assertEqual(JSON.stringify(batches), '[["CAD-1","OPS-2","SEC-1"]]', "one deduplicated request across actual Markdown and refs");
  assertEqual(host.querySelectorAll("button.lnk").length, 2, "unknown id stays plain");
  assertEqual(link(), "/projects/cad/issues/CAD-1", "canonical target");
  const original = button();
  assertCondition(original, "known Markdown id is actionable");
  await React.act(async () => original.click());
  await React.act(async () => host.querySelector<HTMLAnchorElement>("a.threads-ref")!.click());
  assertEqual(opened.join(), "CAD-1,CAD-1", "Markdown and references open the same work item");
  await render("CAD-1 SEC-1 [other](issue:OPS-2) NEW-1", ["CAD-1"]);
  assertEqual(batches[1]?.join(), "NEW-1", "appending a turn reuses hits and misses");
  assertEqual(button(), original, "an added reference does not remount known links");
  original.focus();
  await React.act(async () => {
    applyIssueCollectionChange({ type: "upsert", card: { id: "XYZ-9", project: "xyz" } as IssueCard });
    applyIssueCollectionChange({ type: "delete", id: "XYZ-9" });
  });
  assertEqual(document.activeElement, original, "an unrelated edit or tombstone preserves focus");
  assertEqual(batches.length, 2, "unrelated events do not refetch links");
  response = async () => Response.json({}, { status: 503 });
  await render("CAD-1", ["CAD-1", "EXTRA-2"]);
  assertCondition(!button() && !link(), "failed incremental read closes links");
  assertEqual(batches.length, 3, "no immediate retry loop");
  response = async () => Response.json({ issues: [{ id: "CAD-1", project: "recovered" }] });
  await render("CAD-1", ["CAD-1"]);
  assertEqual(link(), "/projects/recovered/issues/CAD-1", "removing a related ticket retries an unproven answer");

  // The test runtime supports withResolvers ahead of the UI's TypeScript lib.
  const Deferred = Promise as unknown as {
    withResolvers<T>(): { promise: Promise<T>; resolve: (value: T) => void };
  };
  let flush!: () => void;
  const live = new LiveUpdates({
    resync: () => catalog.markInvalid(),
    invalidate: () => {},
    patch: (_, data) => applyIssueCollectionChange({ type: "delete", id: String(data.id) }),
    schedule: (fn) => { flush = fn; return 1 as unknown as ReturnType<typeof setTimeout>; },
    onIssueBatch: (keys) => catalog.setBatchPending(keys === null),
  });
  live.event({ type: "hello", data: '{"entities":true}', id: null });
  const aggregate = async () => React.act(async () => {
    live.event({ type: "issue", data: '{"id":"OTHER-4"}', id: null });
    live.event({ type: "aggregates", data: '{"resources":["projects","overview"]}', id: null });
  });
  for (const selector of ["button.lnk", "a.threads-ref"]) {
    host.querySelector<HTMLElement>(selector)!.focus();
    await aggregate();
    assertCondition(!link() && !button(), "unconfirmed project scope leaves no actionable links");
    await React.act(async () => flush());
    assertEqual(document.activeElement, host.querySelector(selector), "entity plus project aggregate preserves focus");
  }
  const elsewhere = document.body.appendChild(document.createElement("button"));
  await aggregate();
  elsewhere.focus();
  await React.act(async () => flush());
  assertEqual(document.activeElement, elsewhere, "confirmation cannot steal focus back");
  elsewhere.remove();
  live.close();
  const switched = Deferred.withResolvers<Response>();
  response = () => switched.promise;
  await render("", ["OPS-3"]);
  await React.act(async () => applyIssueCollectionChange({ type: "delete", id: "CAD-1" }));
  response = async () => Response.json({ issues: [{ id: "CAD-1", project: "back" }] });
  await render("CAD-1", ["CAD-1"]);
  await React.act(async () => switched.resolve(Response.json({ issues: [{ id: "OPS-3", project: "ops" }] })));
  assertEqual(link(), "/projects/back/issues/CAD-1", "switching back checks a placement changed while away");
  const pending = Deferred.withResolvers<Response>();
  response = () => pending.promise;
  await React.act(async () => applyIssueCollectionChange({ type: "delete", id: "CAD-1" }));
  const whilePending = batches.length;
  await React.act(async () => applyIssueCollectionChange({ type: "delete", id: "OTHER-1" }));
  assertEqual(batches.length, whilePending, "unrelated change does not interrupt pending lookup");
  assertCondition(!link() && !button(), "invalidated grants hide links before refresh");
  response = async () => Response.json({}, { status: 403 });
  await React.act(async () => catalog.markInvalid());
  await React.act(async () => pending.resolve(Response.json({ issues: [{ id: "CAD-1", project: "old" }] })));
  assertCondition(!link() && !button() && !lists, "late data cannot supersede denial or fall back");
  response = async () => Response.json({ issues: [{ id: "CAD-1", project: "new" }, { id: "EXTRA-1", project: "other" }] });
  await React.act(async () => catalog.markInvalid());
  assertCondition(!link() && !button(), "unrequested rows invalidate the response");
  response = async () => Response.json({ issues: [{ id: "CAD-1", project: "moved" }] });
  await React.act(async () => catalog.setBatchPending(true));
  const before = batches.length;
  await React.act(async () => catalog.markInvalid());
  assertEqual(batches.length, before, "wait for live batch flush");
  await React.act(async () => catalog.setBatchPending(false));
  assertEqual(link(), "/projects/moved/issues/CAD-1", "live update repairs a moved link");
  await render("CAD-1", ["CAD-1"], "", "CAD-1");
  assertEqual(destination, "moved/CAD-1", "deep link borrows the visible placement");
  response = async () => Response.json({ issues: [{ id: "OPS-7", project: "ops" }] });
  await render("CAD-1", ["CAD-1"], "", "OPS-7");
  assertEqual(batches.at(-1)?.join(), "OPS-7", "only the nested drawer target needs a lookup");
  assertEqual(destination, "ops/OPS-7", "nested selection has a full issue destination");
  response = async () => Response.json({ issues: [{ id: "OPS-7", project: "new" }] });
  await React.act(async () => applyIssueCollectionChange({ type: "upsert", card: { id: "OPS-7", project: "new" } as IssueCard }));
  assertEqual(destination, "new/OPS-7", "drawer follows a live move without another click");
  response = async () => Response.json({ issues: [] });
  await React.act(async () => applyIssueCollectionChange({ type: "delete", id: "OPS-7" }));
  assertEqual(destination, null, "unavailable drawer target retires immediately");
  await render("");
  response = async () => Response.json({ issues: [] });
  batches.length = 0;
  await render("", Array.from({ length: 65 }, (_, i) => `LAB-${i + 1}`));
  assertEqual(batches.map((batch) => batch.length).join(), "64,1", "large conversations split at the wire limit");
  assertEqual(lists, 0, "modern board never fetches a workspace list");
  await render("");
  const unsubscribe = catalog.subscribe(() => {});
  catalog.streamConnected = true;
  await React.act(async () => catalog.refresh());
  await render("CAD-1", ["CAD-1"]);
  assertEqual(link(), "/projects/cached/issues/CAD-1", "a live observed snapshot is reusable");
  assertEqual(batches.length, 2, "no competing read when current data exists");
  await render("");
  unsubscribe();
  for (const status of [404, 501]) {
    response = async () => Response.json({}, { status });
    await render("CAD-1", ["CAD-1"]);
    assertEqual(link(), "/projects/cached/issues/CAD-1", `older board (${status}) still resolves links`);
    await render("");
    assertCondition(!catalog.observed(), "empty conversation releases legacy list");
  }
  assertEqual(lists, 3, "one borrowed read and one per legacy capability miss");
  const delayed = Deferred.withResolvers<Response>();
  pendingList = delayed.promise;
  await render("", ["CAD-1"]);
  await render("", ["CAD-1"], "CAD-1");
  pendingList = null;
  await React.act(async () => delayed.resolve(Response.json({ issues: workspace })));
  assertEqual(lists, 4, "header search does not repeatedly supersede the older board list");
  assertEqual(searches, 0, "search shares the pending legacy read");
  assertEqual(link(), "/projects/cached/issues/CAD-1", "fallback resolves while search is active");
  assertEqual(host.querySelector("output")?.textContent, "CAD-1", "search uses the settled fallback");
  await render("");

  // Bound traffic rather than wall time. Put one target at the very end of
  // each live catalog to exercise the worst case for the borrowed-list scan.
  for (const size of [1_000, 10_000, 50_000]) {
    workspace = Array.from({ length: size }, (_, i) => ({ id: `LAB-${i + 1}`, project: "lab" }));
    const refs = [workspace[size - 1].id, workspace[size / 2].id, "LAB-1"];
    const index = new Map(workspace.map((card) => [card.id, card]));
    response = async (ids) => Response.json({ issues: ids.map((id) => index.get(id)) });
    const beforeLists = lists;
    const beforeBatches = batches.length;
    await render(`Catalog size ${size}`);
    assertEqual(batches.length, beforeBatches, `no request with zero references at ${size}`);
    await render("", refs);
    assertEqual(batches.length, beforeBatches + 1, `one scoped read at ${size}`);
    assertEqual(batches[beforeBatches].join(), [...refs].sort().join(), `only three IDs at ${size}`);
    assertEqual(host.querySelectorAll("a.threads-ref").length, 3, `three links at ${size}`);
    assertEqual(lists, beforeLists, `no cold workspace list at ${size}`);
    await render("");
    const release = catalog.subscribe(() => {});
    await catalog.refresh();
    await render(`Live catalog size ${size}`);
    await render("", refs);
    assertEqual(link(), `/projects/lab/issues/LAB-${size}`, `last card resolved from ${size}`);
    assertEqual(batches.length, beforeBatches + 1, `no lookup while borrowing ${size}`);
    assertEqual(lists, beforeLists + 1, `only the other subscriber loads ${size}`);
    await render("");
    release();
  }
  const longest = `${"A".repeat(62)}-1`;
  response = async (ids) => Response.json({ issues: ids.map((id) => ({ id, project: "lab" })) });
  await render("", [longest, `A${longest}`, "LAB-1234567890"]);
  assertEqual(batches.at(-1)?.join(), `${longest},LAB-1234567890`, "accept 64 ASCII characters but not 65");
  await React.act(async () => root.unmount());
}
void run();
