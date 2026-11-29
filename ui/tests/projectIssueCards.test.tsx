/** CAD-2913: strict project_ref & issue_ref parsers (copied AOS-828 fixtures), ProjectCard / IssueCard states, TurnSources, and Canvas feed auto-open. */
import type { IssueCard as IssueCardRow, IssueDetail, MilestoneRow, Project } from "../src/lib/types";

export {};
declare function require(name: string): any;
declare const process: { cwd(): string; exit(code: number): never };

const readFixture = (name: string): any =>
  JSON.parse(
    require("fs").readFileSync(`${process.cwd()}/tests/fixtures/chat-cards/${name}.json`, "utf8"),
  );

function check(ok: boolean, what: string): void {
  if (!ok) throw new Error(`projectIssueCards: ${what}`);
}

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`projectIssueCards (${what}): expected ${e}, got ${a}`);
}

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLTextAreaElement",
    "SVGElement",
    "navigator",
    "MutationObserver",
    "ResizeObserver",
    "Event",
    "MouseEvent",
    "KeyboardEvent",
    "location",
    "history",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"]) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    if (id === "react-markdown") return { __esModule: true, default: () => null };
    if (id === "remark-gfm") return { __esModule: true, default: () => undefined };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { act } = require("react") as typeof import("react");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { MilestonesEnabled } = require("../src/lib/boardCapabilities") as typeof import("../src/lib/boardCapabilities");
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const { parseIssueRef, parseProjectRef } = require("../src/features/home/chatCards") as typeof import("../src/features/home/chatCards");
  const { asEntry, mergePage, threadItems } = require("../src/features/home/thread") as typeof import("../src/features/home/thread");
  const { turnSources } = require("../src/features/home/turnCards") as typeof import("../src/features/home/turnCards");
  const { TurnSources } = require("../src/features/home/TurnRichCards") as typeof import("../src/features/home/TurnRichCards");
  const { ProjectCard } = require("../src/features/home/ProjectCard") as typeof import("../src/features/home/ProjectCard");
  const { IssueCard } = require("../src/features/home/IssueCard") as typeof import("../src/features/home/IssueCard");
  const {
    canvasSnapshot,
    closeTab,
    feedCanvas,
    openIssueView,
    openProjectView,
    resetCanvas,
  } = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const { feedParts } = require("../src/features/canvas/feed") as typeof import("../src/features/canvas/feed");

  const entryOf = (raw: Record<string, unknown>) => {
    const e = asEntry({ seq: 1, ...raw });
    check(e !== null, "entry");
    return e!;
  };

  // 1. Strict parser checks against verbatim AOS-828 fixtures.
  const validProj = readFixture("project-ref");
  equal(
    parseProjectRef(entryOf(validProj)),
    {
      project: "mob",
      title: "Q4 Mobile Launch",
      section: "issues",
      filter: "blocked",
      issueId: "MOB-418",
    },
    "valid project_ref fixture",
  );
  const invalidProj = readFixture("project-ref-invalid") as { case: string; entry: Record<string, unknown> }[];
  for (const { case: name, entry } of invalidProj) {
    if (name === "unknown entry key") {
      check("html" in entry && !("html" in entryOf(entry)), "wire strips unknown project_ref entry key");
      continue;
    }
    equal(parseProjectRef(entryOf(entry)), null, `rejects project_ref invalid fixture: ${name}`);
  }

  const validIssue = readFixture("issue-ref");
  equal(
    parseIssueRef(entryOf(validIssue)),
    {
      issue: "MOB-418",
      project: "mob",
      title: "Fix Apple Pay timeout on slow 3G retry",
      tab: "overview",
      trayArtifactId: "art-spec01",
    },
    "valid issue_ref fixture",
  );
  const invalidIssue = readFixture("issue-ref-invalid") as { case: string; entry: Record<string, unknown> }[];
  for (const { case: name, entry } of invalidIssue) {
    if (name === "unknown entry key") {
      check("html" in entry && !("html" in entryOf(entry)), "wire strips unknown issue_ref entry key");
      continue;
    }
    equal(parseIssueRef(entryOf(entry)), null, `rejects issue_ref invalid fixture: ${name}`);
  }

  // 2. Thread & auto-open rules for project_ref and issue_ref.
  const state = mergePage(null, {
    thread: { id: "t" },
    entries: [
      { seq: 1, role: "operator", kind: "message", text: "open mob", message: "m1" },
      { seq: 2, role: "agent", kind: "project_ref", message: "m1", ...validProj },
      { seq: 3, role: "operator", kind: "message", text: "open issue", message: "m2" },
      { seq: 4, role: "agent", kind: "issue_ref", message: "m2", ...validIssue },
    ],
  });
  const items = threadItems(state);
  check(items.some((i) => i.type === "project"), "project_ref yields project item");
  check(items.some((i) => i.type === "issue"), "issue_ref yields issue item");

  // History never auto-opens.
  resetCanvas("c", "k", "home");
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", ...feedParts(items.slice(0, 2), 4, null) });
  equal([canvasSnapshot().tabs.length, canvasSnapshot().open], [0, false], "history project card does not auto-open");

  // Member chat (autoOpen: false) never auto-opens.
  resetCanvas("c", "k", "home");
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", autoOpen: false, ...feedParts(items.slice(0, 2), 0, null) });
  equal([canvasSnapshot().tabs.length, canvasSnapshot().open], [0, false], "member chat never auto-opens");

  // Live operator turn opens project once, close remembers turn, next turn opens issue.
  resetCanvas("c", "k", "home");
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", ...feedParts(items.slice(0, 2), 0, null) });
  equal([canvasSnapshot().active, canvasSnapshot().open], ["project:mob", true], "live project card auto-opens");
  closeTab("project:mob");
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", ...feedParts(items.slice(0, 2), 0, null) });
  equal(canvasSnapshot().open, false, "closed turn stays closed");
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", ...feedParts(items, 0, null) });
  equal([canvasSnapshot().active, canvasSnapshot().open], ["issue:MOB-418", true], "next turn live issue card auto-opens");

  // 3. TurnSources extracts "project" and "issue" from board_canvas_open / board_list_issues / board_read_issue.
  const sources = turnSources([
    { seq: 1, role: "agent", kind: "tool_call", text: 'board_list_issues {"project":"mob"}', message: "m1", payload: null },
    { seq: 2, role: "agent", kind: "tool_call", text: 'board_read_issue {"issueId":"MOB-418"}', message: "m1", payload: null },
    { seq: 3, role: "agent", kind: "tool_call", text: 'board_canvas_open {"project":"ops"}', message: "m1", payload: null },
    { seq: 4, role: "agent", kind: "tool_call", text: 'board_canvas_open {"issue_id":"OPS-9"}', message: "m1", payload: null },
  ]);
  equal(
    sources.map((s) => [s.kind, s.target]),
    [
      ["project", "mob"],
      ["issue", "MOB-418"],
      ["project", "ops"],
      ["issue", "OPS-9"],
    ],
    "turnSources extracts project and issue sources",
  );

  // 4. Component rendering across open/closed/denied/missing/malformed states under happy-dom.
  const projRow: Project = {
    key: "mob",
    name: "Q4 Mobile Launch",
    prefix: "MOB",
    goal: "Ship Apple Pay retry cleanly.",
    components: [],
    repos: [],
    issues: 2,
  };
  const issueRow: IssueCardRow = {
    id: "MOB-418",
    project: "mob",
    title: "Fix Apple Pay timeout on slow 3G retry",
    priority: "P1",
    status: "doing",
    status_source: "file",
    blocked: true,
    blocked_by: ["MOB-400"],
    blocked_reason: "Waiting on gateway sandbox",
    checks: { done: 2, total: 3 },
    container: false,
    counts: { artifacts: 0, comments: 0, refs: 0 },
    created: "2026-11-28T00:00:00Z",
    paths: [],
    ready: false,
    refs: [{ kind: "pr", label: "PR #91", url: "https://example.invalid/pr/91" }],
    relates: [],
    rev: "wrev_1",
    tags: [],
    work: { type: "task", type_source: "implicit", weight: 1 },
  };
  const issueDetail: IssueDetail = {
    ...issueRow,
    frontmatter: {},
    body: "## Acceptance\n\n- [ ] Handle 3G timeout",
    path: "",
    comments: [],
    notes_chain: [],
    artifacts: [{ name: "spec.md", size: 24 }],
    activity: [],
    links: { children: [], blocked_by: [], blocks: [], relates: [], duplicates: [] },
  };
  const milestoneRow: MilestoneRow = {
    project: "mob",
    id: "m1",
    title: "iOS Beta",
    exit: "All P1 closed",
    configured: true,
    status: "active",
    progress: { counts: { total: 2, open: 1, doing: 0, done: 1, review: 0, blocked: 1, dropped: 0 }, done_weight: 1, ratio: 0.5, total_weight: 2 },
    health: { state: "at_risk", reasons: [] },
    epics: [],
    issues: [],
  };

  let mode: "ok" | "denied" | "missing" = "ok";
  let milestonesFetchCount = 0;
  const origFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.includes("/api/milestones")) milestonesFetchCount += 1;
    if (mode === "denied") {
      return new Response(JSON.stringify({ error: "Forbidden: 403 no access" }), { status: 403 });
    }
    if (mode === "missing") {
      return new Response(JSON.stringify({ error: "Not found" }), { status: 404 });
    }
    if (url.includes("/api/projects")) {
      return new Response(JSON.stringify({ projects: [projRow] }), { status: 200 });
    }
    if (url.includes("/api/milestones")) {
      return new Response(JSON.stringify({ milestones: [milestoneRow] }), { status: 200 });
    }
    if (url.includes("/api/issues/MOB-418")) {
      return new Response(JSON.stringify(issueDetail), { status: 200 });
    }
    if (url.includes("/api/issues")) {
      return new Response(JSON.stringify({ issues: [issueRow], refresh_error: false }), { status: 200 });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const flush = async () => {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 15));
    });
  };

  try {
    // 4a. Closed accessible cards + TurnSources click.
    mode = "ok";
    resetCanvas("c", "k", "home");
    resources.projects.write(() => [projRow]);
    resources.issues.write(() => [issueRow]);
    resources.milestones("mob").write(() => [milestoneRow]);
    resources.issue("MOB-418").write(() => issueDetail);

    await act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(
            React.Fragment,
            null,
            React.createElement(ProjectCard, { entry: entryOf(validProj) }),
            React.createElement(IssueCard, { entry: entryOf(validIssue) }),
            React.createElement(TurnSources, { sources: [{ kind: "project", key: "project:mob", label: "mob", target: "mob" }], artifacts: [] }),
          ),
        ),
      );
    });
    await flush();

    check(container.innerHTML.includes('data-card-state="closed"'), "cards start in closed state");
    check(container.innerHTML.includes("data-project-triage"), "project card shows Triage blocked");
    check(container.innerHTML.includes("data-project-open"), "project card shows Open in canvas");
    check(container.innerHTML.includes("data-issue-inspect-project"), "issue card shows Inspect in project");
    check(container.innerHTML.includes("data-issue-open"), "issue card shows Open in canvas");
    check(container.innerHTML.includes("PR #91") && container.innerHTML.includes("CI 2/3"), "issue card shows PR and CI meta");

    // Clicking TurnSources project chip opens project canvas tab.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-source-kind="project"]')!.click();
    });
    equal([canvasSnapshot().open, canvasSnapshot().active], [true, "project:mob"], "TurnSources project chip opens project canvas");

    // Project card moves to In canvas (`showing`).
    await flush();
    const projEl = container.querySelector('[data-kind="project_ref"]')!;
    equal(projEl.getAttribute("data-card-state"), "showing", "project card shows showing when focused");
    check(projEl.textContent?.includes("In canvas") ?? false, "project card shows compact In canvas badge");

    // Issue Open -> Issue card moves to In canvas (`showing`).
    openIssueView({ issue: "MOB-418", project: "mob", title: issueRow.title });
    await flush();
    const issueEl = container.querySelector('[data-kind="issue_ref"]')!;
    equal(issueEl.getAttribute("data-card-state"), "showing", "issue card shows showing when focused");
    check(issueEl.textContent?.includes("In canvas") ?? false, "issue card shows compact In canvas badge");

    // 4b. Denied (403 No access): zero metrics/issues/links exposed.
    mode = "denied";
    resetCanvas("c", "k", "home");
    resources.projects.reset();
    resources.issues.reset();
    resources.milestones("mob").reset();
    resources.issue("MOB-418").reset();

    await act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(
            "div",
            { key: "denied" },
            React.createElement(ProjectCard, { entry: entryOf(validProj) }),
            React.createElement(IssueCard, { entry: entryOf(validIssue) }),
          ),
        ),
      );
    });
    await act(async () => {
      await Promise.allSettled([
        resources.projects.refresh(),
        resources.issues.refresh(),
        resources.milestones("mob").refresh(),
        resources.issue("MOB-418").refresh(),
      ]);
    });
    await flush();

    const deniedProj = container.querySelector('[data-kind="project_ref"]')!;
    const deniedIssue = container.querySelector('[data-kind="issue_ref"]')!;
    equal(deniedProj.getAttribute("data-card-state"), "denied", "denied project card state");
    equal(deniedIssue.getAttribute("data-card-state"), "denied", "denied issue card state");
    check(!container.innerHTML.includes("PR #91"), "denied card hides PR meta");
    check(!container.innerHTML.includes("iOS Beta"), "denied card hides milestone");
    check(!container.innerHTML.includes("data-project-open") && !container.innerHTML.includes("data-issue-open"), "denied cards hide Open buttons");

    // 4c. Missing (404 Not found) and malformed fallback text line.
    mode = "missing";
    resources.projects.reset();
    resources.issues.reset();
    resources.milestones("mob").reset();
    resources.issue("MOB-418").reset();

    const malformed = JSON.parse(JSON.stringify(validProj));
    malformed.payload.url = "https://bad.example";
    await act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(
            "div",
            { key: "missing" },
            React.createElement(ProjectCard, { entry: entryOf(validProj) }),
            React.createElement(ProjectCard, { entry: entryOf(malformed) }),
            React.createElement(IssueCard, { entry: entryOf(validIssue) }),
          ),
        ),
      );
    });
    await act(async () => {
      await Promise.allSettled([
        resources.projects.refresh(),
        resources.issues.refresh(),
        resources.milestones("mob").refresh(),
        resources.issue("MOB-418").refresh(),
      ]);
    });
    await flush();
    check(container.innerHTML.includes('data-card-state="missing"'), "404 shows missing state");
    check(container.innerHTML.includes("chatcard-line"), "malformed payload renders plain text line");

    // 4d. Milestones disabled capability skips /api/milestones fetch and hides milestone line.
    mode = "ok";
    resources.milestones("mob").reset();
    milestonesFetchCount = 0;
    await act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(
            MilestonesEnabled.Provider,
            { value: false },
            React.createElement(
              "div",
              { key: "no-milestones" },
              React.createElement(ProjectCard, { entry: entryOf(validProj) }),
            ),
          ),
        ),
      );
    });
    await flush();
    equal(milestonesFetchCount, 0, "ProjectCard skips /api/milestones when MilestonesEnabled is false");

    // Keep unused import check satisfied cleanly.
    void openProjectView;
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    globalThis.fetch = origFetch;
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
