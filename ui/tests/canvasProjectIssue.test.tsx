/** CAD-2913: Canvas Project & Issue views, layered drill-in sheet, queue stepper, Escape layering, reference tray snap/swap, and Ask-to-change/Ask-about-this composer refs. */
import type { IssueCard as IssueCardRow, IssueDetail, MilestoneRow, Project } from "../src/lib/types";

export {};
declare function require(name: string): any;
declare const process: { exit(code: number): never };

function check(ok: boolean, what: string): void {
  if (!ok) throw new Error(`canvasProjectIssue: ${what}`);
}

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`canvasProjectIssue (${what}): expected ${e}, got ${a}`);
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
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const {
    composerDraftState,
  } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  const {
    filterProjectIssues,
    issueViewId,
    normalizeIssueView,
    normalizeProjectView,
    projectStats,
    projectViewId,
    stepQueueIssue,
  } = require("../src/features/canvas/boardView") as typeof import("../src/features/canvas/boardView");
  const {
    canvasSnapshot,
    closeDrawer,
    closeProjectDrillInIssue,
    openIssueView,
    openProjectDrillInIssue,
    openProjectView,
    resetCanvas,
    setIssueTraySnap,
    swapIssueTray,
    useCanvas,
  } = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const ProjectViewBody = (require("../src/features/canvas/ProjectViewBody") as typeof import("../src/features/canvas/ProjectViewBody")).default;
  const IssueViewBody = (require("../src/features/canvas/IssueViewBody") as typeof import("../src/features/canvas/IssueViewBody")).default;

  // 1. Pure boardView helpers.
  equal(normalizeProjectView({ project: "BAD KEY" }), null, "rejects invalid project key");
  equal(normalizeIssueView({ issue: "lowercase-1" }), null, "rejects invalid issue id");

  const projRow: Project = {
    key: "mob",
    name: "Q4 Mobile Launch",
    prefix: "MOB",
    goal: "Ship retry path",
    components: [],
    repos: [],
    issues: 3,
  };
  const issues: IssueCardRow[] = [
    {
      id: "MOB-101",
      project: "mob",
      title: "Fix retry timeout",
      priority: "P0",
      status: "doing",
      status_source: "file",
      blocked: true,
      blocked_by: ["MOB-100"],
      blocked_reason: "Sandbox key pending",
      checks: { done: 1, total: 2 },
      container: false,
      counts: { artifacts: 0, comments: 0, refs: 0 },
      created: "2026-11-28T00:00:00Z",
      paths: [],
      ready: false,
      refs: [],
      relates: [],
      rev: "wrev_1",
      tags: [],
      work: { type: "task", type_source: "implicit", weight: 1 },
    },
    {
      id: "MOB-102",
      project: "mob",
      title: "Verify receipt fallback",
      priority: "P1",
      status: "review",
      status_source: "file",
      blocked: true,
      blocked_by: [],
      blocked_reason: "Needs manual QA",
      checks: { done: 2, total: 2 },
      container: false,
      counts: { artifacts: 0, comments: 0, refs: 0 },
      created: "2026-11-28T01:00:00Z",
      paths: [],
      ready: false,
      refs: [],
      relates: [],
      rev: "wrev_2",
      tags: [],
      work: { type: "task", type_source: "implicit", weight: 1 },
    },
    {
      id: "MOB-103",
      project: "mob",
      title: "Update telemetry dashboard",
      priority: "P2",
      status: "done",
      status_source: "file",
      blocked: false,
      blocked_by: [],
      checks: { done: 1, total: 1 },
      container: false,
      counts: { artifacts: 0, comments: 0, refs: 0 },
      created: "2026-11-28T02:00:00Z",
      paths: [],
      ready: true,
      refs: [],
      relates: [],
      rev: "wrev_3",
      tags: [],
      work: { type: "task", type_source: "implicit", weight: 1 },
    },
  ];
  const detailOf = (row: IssueCardRow): IssueDetail => ({
    ...row,
    frontmatter: {},
    body: "## Acceptance\n\n- [x] Repro captured\n- [ ] Fix retry",
    path: "",
    comments: [],
    notes_chain: [],
    artifacts: [{ name: "spec.md", size: 120 }],
    activity: [],
    links: { children: [], blocked_by: [], blocks: [], relates: [], duplicates: [] },
  });
  const milestones: MilestoneRow[] = [];

  equal(
    filterProjectIssues(issues, "mob", "blocked").map((i) => i.id),
    ["MOB-101", "MOB-102"],
    "blocked filter",
  );
  equal(
    filterProjectIssues(issues, "mob", "review").map((i) => i.id),
    ["MOB-102"],
    "review filter",
  );
  equal(
    filterProjectIssues(issues, "mob", "p1").map((i) => i.id),
    ["MOB-101", "MOB-102"],
    "p1 filter includes P0 and P1",
  );
  equal(
    stepQueueIssue(filterProjectIssues(issues, "mob", "blocked"), "MOB-101"),
    { index: 1, total: 2, prevId: null, nextId: "MOB-102" },
    "queue step first",
  );
  equal(
    projectStats(issues, "mob"),
    { total: 3, done: 1, open: 2, doing: 1, review: 1, blocked: 2, progressPct: 33, health: "blocked" },
    "projectStats calculation",
  );

  // 2. Store transitions for project, drill-in, issue tray, snap, swap.
  resetCanvas("c1", "comp1", "home");
  check(openProjectView({ project: "mob", title: "Q4 Mobile Launch", section: "issues", filter: "blocked" }), "openProjectView returns true");
  const pTabId = projectViewId("mob");
  openProjectDrillInIssue(pTabId, "MOB-101");
  equal(canvasSnapshot().tabs.find((t) => t.id === pTabId)?.project?.issueId, "MOB-101", "drill-in sets issueId");
  closeProjectDrillInIssue(pTabId);
  equal(canvasSnapshot().tabs.find((t) => t.id === pTabId)?.project?.issueId, null, "closeProjectDrillInIssue clears issueId");

  check(openIssueView({ issue: "MOB-101", project: "mob", title: "Fix retry timeout", trayArtifactId: "art-spec01" }), "openIssueView returns true");
  const iTabId = issueViewId("MOB-101");
  setIssueTraySnap(iTabId, "full");
  swapIssueTray(iTabId);
  const iTab = canvasSnapshot().tabs.find((t) => t.id === iTabId)?.issue;
  equal([iTab?.traySnap, iTab?.swapped], ["full", true], "tray snap and swap update store");

  // 3. Rendered ProjectViewBody drill-in sheet, queue stepper, peek strip, and Escape layering + IssueViewBody tray controls.
  const origFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.includes("/api/projects")) return new Response(JSON.stringify({ projects: [projRow] }), { status: 200 });
    if (url.includes("/api/milestones")) return new Response(JSON.stringify({ milestones }), { status: 200 });
    if (url.includes("/api/issues/MOB-101")) return new Response(JSON.stringify(detailOf(issues[0]!)), { status: 200 });
    if (url.includes("/api/issues/MOB-102")) return new Response(JSON.stringify(detailOf(issues[1]!)), { status: 200 });
    if (url.includes("/api/issues")) return new Response(JSON.stringify({ issues, refresh_error: false }), { status: 200 });
    if (url.includes("/artifacts/art-spec01")) {
      return new Response("# Spec doc\n\nSynthetic specification text.", {
        status: 200,
        headers: { "content-type": "text/markdown" },
      });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const flush = async () => {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
  };

  function ProjectHarness() {
    const canvas = useCanvas();
    const tab = canvas.tabs.find((t) => t.id === pTabId);
    if (!tab?.project) return null;
    return React.createElement(
      LocaleProvider,
      null,
      React.createElement(ProjectViewBody, {
        tabId: tab.id,
        view: tab.project,
        conversation: "c1",
        composerKey: "comp1",
        sheet: false,
        expanded: false,
        canExpand: true,
        onExpand: () => {},
        onClose: closeDrawer,
      }),
    );
  }

  function IssueHarness() {
    const canvas = useCanvas();
    const tab = canvas.tabs.find((t) => t.id === iTabId);
    if (!tab?.issue) return null;
    return React.createElement(
      LocaleProvider,
      null,
      React.createElement(IssueViewBody, {
        tabId: tab.id,
        view: tab.issue,
        conversation: "c1",
        composerKey: "comp1",
        sheet: false,
        expanded: false,
        canExpand: true,
        onExpand: () => {},
        onClose: closeDrawer,
      }),
    );
  }

  try {
    resetCanvas("c1", "comp1", "home");
    resources.projects.write(() => [projRow]);
    resources.issues.write(() => issues);
    resources.milestones("mob").write(() => milestones);
    resources.issue("MOB-101").write(() => detailOf(issues[0]!));
    resources.issue("MOB-102").write(() => detailOf(issues[1]!));

    openProjectView({
      project: "mob",
      title: "Q4 Mobile Launch",
      section: "issues",
      filter: "blocked",
      issueId: "MOB-101",
    });

    await act(async () => {
      root.render(React.createElement(ProjectHarness));
    });
    await flush();

    check(container.querySelector('[data-project-drill-sheet="MOB-101"]') !== null, "drill-in sheet renders MOB-101");
    equal(container.querySelector('[data-queue-pos]')?.textContent?.trim(), "1 / 2", "queue stepper shows 1 / 2");

    // Step forward via Next button.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-queue-next]")!.click();
    });
    await flush();
    check(container.querySelector('[data-project-drill-sheet="MOB-102"]') !== null, "Next steps to MOB-102");
    equal(container.querySelector('[data-queue-pos]')?.textContent?.trim(), "2 / 2", "queue stepper shows 2 / 2");

    // Press Escape: peels off drill-in sheet while keeping Project Canvas open.
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await flush();
    equal(canvasSnapshot().open, true, "Escape on drill-in sheet keeps Project Canvas open");
    equal(canvasSnapshot().tabs.find((t) => t.id === pTabId)?.project?.issueId, null, "Escape clears drill-in issueId");
    check(container.querySelector("[data-project-drill-layer]") === null, "drill-in sheet unmounted after Escape");

    // Reopen via row click, close via left peek strip.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-open-drill="MOB-101"]')!.click();
    });
    await flush();
    check(container.querySelector('[data-project-drill-sheet="MOB-101"]') !== null, "row click opens drill-in sheet");
    await act(async () => {
      container.querySelector<HTMLElement>("[data-project-peek-strip]")!.click();
    });
    await flush();
    check(container.querySelector("[data-project-drill-layer]") === null, "peek strip click closes drill-in sheet");

    // Standalone IssueViewBody with reference tray: Min / Peek / Full, Swap, and Ask about this.
    openIssueView({
      issue: "MOB-101",
      project: "mob",
      title: "Fix retry timeout",
      trayArtifactId: "art-spec01",
    });
    await act(async () => {
      root.render(React.createElement(IssueHarness));
    });
    await flush();

    equal(container.querySelector("[data-reference-tray]")?.getAttribute("data-snap"), "peek", "tray defaults to peek");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-tray-snap="min"]')!.click();
    });
    await flush();
    equal(container.querySelector("[data-reference-tray]")?.getAttribute("data-snap"), "min", "tray snaps to min");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-tray-snap="full"]')!.click();
    });
    await flush();
    equal(container.querySelector("[data-reference-tray]")?.getAttribute("data-snap"), "full", "tray snaps to full");

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-tray-swap]")!.click();
    });
    await flush();
    equal(container.querySelector("[data-primary-pane]")?.getAttribute("data-primary-pane"), "artifact", "Swap promotes artifact to primary pane");
    equal(container.querySelector("[data-tray-pane]")?.getAttribute("data-tray-pane"), "issue", "Swap moves issue into bottom tray");

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-issue-ask]")!.click();
    });
    const draft = composerDraftState("comp1");
    check(draft.refs.some((r) => r.kind === "issue" && r.id === "MOB-101"), "Ask about this adds issue ref to composer");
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
