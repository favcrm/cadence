import { assertCondition, assertEqual, installHostedDom } from "./hostedDom.fixture";
import type { IssueCard } from "../src/lib/types";

declare function require<T>(name: string): T;
installHostedDom("http://localhost/threads");
const React = require<typeof import("react")>("react");
const { createRoot } = require<typeof import("react-dom/client")>("react-dom/client");
const { Resource } = require<typeof import("../src/lib/cache")>("../src/lib/cache");
const { ObserveIssue } = require<typeof import("../src/ui/IssueReference")>("../src/ui/IssueReference");
const { EntryRow } = require<typeof import("../src/features/threads/ThreadsTimelineRows")>("../src/features/threads/ThreadsTimelineRows");
const { OpenWorkItem } = require<typeof import("../src/features/threads/IssueRefLink")>("../src/features/threads/IssueRefLink");
const { useThreadIssueProjects } = require<typeof import("../src/features/threads/useThreadIssueProjects")>("../src/features/threads/useThreadIssueProjects");
const { NavigationProvider } = require<typeof import("../screen-ui/src/navigation")>("../screen-ui/src/navigation");
const { hostNavigation } = require<typeof import("../src/ui/hostNavigation")>("../src/ui/hostNavigation");

const batches: string[][] = [];
let response: (ids: string[]) => Promise<Response> = async (ids) => Response.json({
  issues: ids.filter((id) => id !== "SEC-1").map((id) => ({ id, project: "cad" })),
});
globalThis.fetch = async (path) => {
  const url = new URL(String(path), location.href);
  assertEqual(url.pathname, "/api/issue-projects", "only scoped reads");
  const ids = url.searchParams.getAll("id");
  batches.push(ids);
  return response(ids);
};
let lists = 0;
const catalog = new Resource<IssueCard[]>(async () => {
  lists++;
  return [{ id: "CAD-1", project: "cached" } as IssueCard];
}, { discardWhenUnused: true });
const opened: string[] = [];
function Conversation({ text, refs }: { text: string; refs: string[] }) {
  const { observe, issueProjects } = useThreadIssueProjects(catalog);
  return (
    <NavigationProvider adapter={hostNavigation}>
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
  const render = (text: string, refs: string[] = []) => React.act(async () => root.render(<Conversation text={text} refs={refs} />));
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
  assertEqual(opened.join(), "CAD-1", "resolved id opens shared detail");
  await render("CAD-1 SEC-1 [other](issue:OPS-2) NEW-1", ["CAD-1"]);
  assertEqual(batches[1]?.join(), "NEW-1", "appending a turn reuses hits and misses");
  assertEqual(button(), original, "an added reference does not remount known links");

  // The test runtime supports withResolvers ahead of the UI's TypeScript lib.
  const Deferred = Promise as unknown as {
    withResolvers<T>(): { promise: Promise<T>; resolve: (value: T) => void };
  };
  const pending = Deferred.withResolvers<Response>();
  response = () => pending.promise;
  await React.act(async () => catalog.markInvalid());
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
  await React.act(async () => root.unmount());
}
void run();
