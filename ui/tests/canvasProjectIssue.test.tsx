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
    setComposerContent,
    setComposerDraft,
    setComposerRefs,
  } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  const {
    extractIssueArtifactLinks,
    filterProjectIssues,
    issueViewId,
    normalizeIssueCanvasTab,
    normalizeIssueView,
    normalizeProjectView,
    projectStats,
    projectViewId,
    resolveTrayArtifactLabel,
    stepQueueIssue,
  } = require("../src/features/canvas/boardView") as typeof import("../src/features/canvas/boardView");
  const {
    canvasSnapshot,
    closeDrawer,
    closeProjectDrillInIssue,
    ensureArtifactTab,
    openArtifact,
    openIssueView,
    openProjectDrillInIssue,
    openProjectView,
    resetCanvas,
    useCanvas,
  } = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const CanvasDrawer = (require("../src/features/canvas/CanvasDrawer") as typeof import("../src/features/canvas/CanvasDrawer")).default;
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
  equal(normalizeIssueCanvasTab("evidence"), "details", "evidence normalizes to details");
  equal(normalizeIssueCanvasTab("activity"), "activity", "activity normalizes to activity");
  equal(
    resolveTrayArtifactLabel(
      {
        ...detailOf(issues[0]!),
        artifacts: [{ name: "hosted:Customer-Recovery-Proposal--art-spec01-v2.pdf", size: 629 }],
      },
      "art-spec01",
    ),
    "Customer-Recovery-Proposal-v2.pdf",
    "resolveTrayArtifactLabel extracts clean human filename from hosted artifact name",
  );

  equal(
    extractIssueArtifactLinks(
      {
        ...detailOf(issues[0]!),
        body: "See art-spec01 and art-notes2 for details.",
        artifacts: [
          { name: "hosted:Customer-Recovery-Proposal--art-spec01-v2.pdf", size: 629 },
          { name: "hosted:trace-shot.png", size: 2048 },
        ],
        local_assignment: {
          available: true,
          reason: null,
          assignments: [
            { target: "worker", state: "done", deliverable: { type: "artifact", ref: "art-spec01" } },
          ],
        },
      },
      "art-spec01",
    ),
    [
      {
        id: "art-spec01",
        label: "Customer-Recovery-Proposal-v2.pdf",
        kind: "pdf",
        size: 629,
        rawName: "hosted:Customer-Recovery-Proposal--art-spec01-v2.pdf",
      },
      {
        id: "art-notes2",
        label: "art-notes2",
        kind: "md",
      },
    ],
    "extractIssueArtifactLinks deduplicates linked artifact refs and preserves size/rawName",
  );

  // 2. Store transitions for project, drill-in, and sibling artifact tabs.
  resetCanvas("c1", "comp1", "home");
  check(openProjectView({ project: "mob", title: "Q4 Mobile Launch", section: "issues", filter: "blocked" }), "openProjectView returns true");
  const pTabId = projectViewId("mob");
  openProjectDrillInIssue(pTabId, "MOB-101");
  equal(canvasSnapshot().tabs.find((t) => t.id === pTabId)?.project?.issueId, "MOB-101", "drill-in sets issueId");
  closeProjectDrillInIssue(pTabId);
  equal(canvasSnapshot().tabs.find((t) => t.id === pTabId)?.project?.issueId, null, "closeProjectDrillInIssue clears issueId");

  check(openIssueView({ issue: "MOB-101", project: "mob", title: "Fix retry timeout", trayArtifactId: "art-spec01" }), "openIssueView returns true");
  const iTabId = issueViewId("MOB-101");
  const iTab = canvasSnapshot().tabs.find((t) => t.id === iTabId)?.issue;
  equal(iTab?.trayArtifactId, "art-spec01", "issue view records linked trayArtifactId");
  ensureArtifactTab({
    id: "art-spec01",
    version: 1,
    kind: "md",
    title: "Retry-Spec-v2.md",
    sourceIssue: { issue: "MOB-101", project: "mob", title: "Fix retry timeout" },
  });
  equal(canvasSnapshot().active, iTabId, "ensureArtifactTab opens sibling tab without stealing focus");
  equal(
    canvasSnapshot().tabs.find((t) => t.id === "art-spec01")?.sourceIssue?.issue,
    "MOB-101",
    "sibling artifact tab records sourceIssue back-link",
  );
  openArtifact(
    {
      id: "art-spec01",
      version: 1,
      kind: "md",
      title: "Retry-Spec-v2.md",
    },
    { focus: true },
  );
  equal(canvasSnapshot().active, "art-spec01", "openArtifact with focus activates sibling tab and preserves sourceIssue");
  equal(
    canvasSnapshot().tabs.find((t) => t.id === "art-spec01")?.sourceIssue?.issue,
    "MOB-101",
    "openArtifact preserves existing sourceIssue when focus caller omits it",
  );

  // 3. Rendered ProjectViewBody drill-in sheet, queue stepper, peek strip, and Escape layering + IssueViewBody tray controls.
  let mob101Detail = detailOf(issues[0]!);
  const origFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.includes("/api/projects")) return new Response(JSON.stringify({ projects: [projRow] }), { status: 200 });
    if (url.includes("/api/milestones")) return new Response(JSON.stringify({ milestones }), { status: 200 });
    if (url.includes("/api/issues/MOB-101")) return new Response(JSON.stringify(mob101Detail), { status: 200 });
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

  function ProjectHarness({ milestonesEnabled = true }: { milestonesEnabled?: boolean }) {
    const canvas = useCanvas();
    const tab = canvas.tabs.find((t) => t.id === pTabId);
    if (!tab?.project) return null;
    return React.createElement(
      LocaleProvider,
      null,
      React.createElement(ProjectViewBody, {
        tabId: tab.id,
        view: tab.project,
        composerKey: "comp1",
        sheet: false,
        expanded: false,
        canExpand: true,
        onExpand: () => {},
        onClose: closeDrawer,
        milestonesEnabled,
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
    const clickIssueAction = async (selector: string) => {
      await act(async () => container.querySelector<HTMLButtonElement>(selector)!.click());
    };
    await clickIssueAction("[data-issue-ask]");
    equal(composerDraftState("comp1").text, "What needs to happen next on MOB-101?", "first issue suggests a question");
    const unrelated = { kind: "topic", id: "Release" };
    setComposerRefs("comp1", [...composerDraftState("comp1").refs, unrelated]);

    // Step forward via Next button.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-queue-next]")!.click();
    });
    await flush();
    check(container.querySelector('[data-project-drill-sheet="MOB-102"]') !== null, "Next steps to MOB-102");
    equal(container.querySelector('[data-queue-pos]')?.textContent?.trim(), "2 / 2", "queue stepper shows 2 / 2");
    await clickIssueAction("[data-issue-ask]");
    equal(
      [composerDraftState("comp1").text, composerDraftState("comp1").refs],
      ["What needs to happen next on MOB-102?", [unrelated, { kind: "issue", id: "MOB-102" }]],
      "a different issue replaces an untouched question without losing unrelated refs",
    );
    const authored = "Can we ship without this?";
    setComposerDraft("comp1", authored);
    setComposerRefs("comp1", [{ kind: "issue", id: "MOB-102" }, unrelated]);
    await clickIssueAction("[data-queue-prev]");
    await act(async () => resources.issue("MOB-101").refresh());
    await clickIssueAction("[data-issue-ask]");
    equal(composerDraftState("comp1").refs[0]?.id, "MOB-102", "offering a new source keeps the old citation");
    await clickIssueAction(".cv-issue-source-choice button:first-child");
    equal(composerDraftState("comp1").refs[0]?.id, "MOB-102", "keeping the draft does not replace the citation");
    await clickIssueAction("[data-issue-ask]");
    setComposerDraft("comp1", `${authored} Please explain.`);
    await clickIssueAction(".cv-issue-source-choice button:last-child");
    equal(composerDraftState("comp1").refs[0]?.id, "MOB-102", "a stale decision cannot retarget a changed draft");
    await clickIssueAction("[data-issue-ask]");
    await clickIssueAction(".cv-issue-source-choice button:last-child");
    equal(
      [composerDraftState("comp1").text, composerDraftState("comp1").refs],
      [`${authored} Please explain.`, [{ kind: "topic", id: "Release" }, { kind: "issue", id: "MOB-101" }]],
      "confirmation changes only the issue source",
    );
    await clickIssueAction("[data-queue-next]");
    await act(async () => resources.issue("MOB-102").refresh());
    await clickIssueAction("[data-issue-ask]");
    check(container.querySelector(".cv-issue-source-choice") !== null, "authored draft prompts on another issue");
    setComposerContent("comp1", "", []);
    await clickIssueAction("[data-issue-ask]");
    equal(composerDraftState("comp1").text, "What needs to happen next on MOB-102?", "fresh Ask seeds the now empty draft");
    check(container.querySelector(".cv-issue-source-choice") === null, "fresh Ask dismisses the superseded prompt");
    setComposerContent("comp1", "", []);

    // Press Escape: peels off drill-in sheet while keeping Project Canvas open.
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await flush();
    equal(canvasSnapshot().open, true, "Escape on drill-in sheet keeps Project Canvas open");
    equal(canvasSnapshot().tabs.find((t) => t.id === pTabId)?.project?.issueId, null, "Escape clears drill-in issueId");
    check(container.querySelector("[data-project-drill-layer]") === null, "drill-in sheet unmounted after Escape");

    // Reopen via row click, close via left peek strip; verify summary strip + hairline rows + disabled milestones gate.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-open-drill="MOB-101"]')!.click();
    });
    await flush();
    check(container.querySelector('[data-project-drill-sheet="MOB-101"]') !== null, "row click opens drill-in sheet");
    check(container.querySelector("[data-issue-drill-bar]") !== null, "drill-in renders 36px breadcrumb strip");
    await act(async () => {
      container.querySelector<HTMLElement>("[data-project-peek-strip]")!.click();
    });
    await flush();
    check(container.querySelector("[data-project-drill-layer]") === null, "peek strip click closes drill-in sheet");
    check(container.querySelector("[data-project-stat-strip]") !== null, "project renders inline summary strip");
    check(container.querySelectorAll(".cv-hairline-row").length >= 2, "project renders flat hairline issue rows");

    openProjectView({ project: "mob", section: "milestones" });
    await act(async () => {
      root.render(React.createElement(ProjectHarness, { milestonesEnabled: false }));
    });
    await flush();
    check(
      container.querySelector('[data-project-section="milestones"]') === null,
      "hides Milestones tab when milestonesEnabled=false",
    );
    check(
      container.querySelector('[data-project-panel="issues"]') !== null,
      "falls back to queue when milestones unavailable",
    );

    // Standalone IssueViewBody renders full-height without bottom split tray, opens sibling artifact tab, dedupes Evidence, and navigates back via CanvasDrawer chip.
    mob101Detail = {
      ...detailOf(issues[0]!),
      artifacts: [
        { name: "hosted:Retry-Spec--art-spec01-v2.md", size: 120 },
        { name: "hosted:trace-shot.png", size: 420 },
      ],
    };
    resetCanvas("c1", "comp1", "home");
    resources.issue("MOB-101").write(() => mob101Detail);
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

    check(container.querySelector("[data-reference-tray]") === null, "bottom split reference tray is removed");
    check(container.querySelector(".cv-tray") === null, "no .cv-tray element renders");
    check(container.querySelector('[data-issue-tab="details"]') !== null, "issue consolidates into Details tab");
    check(container.querySelector('[data-issue-tab="activity"]') !== null, "issue provides Activity tab");

    equal(canvasSnapshot().active, iTabId, "opening issue keeps focus on issue tab while registering sibling artifact tab");
    equal(
      canvasSnapshot().tabs.find((t) => t.id === "art-spec01")?.title,
      "Retry-Spec-v2.md",
      "sibling artifact tab uses resolved human filename",
    );
    check(
      container.querySelector('[data-open-artifact-tab="art-spec01"]')?.textContent?.includes("Retry-Spec-v2.md") ?? false,
      "clickable hairline row displays clean human filename",
    );
    check(
      container.querySelectorAll(".issue-evidence-row").length === 0,
      "linked non-image art-* file is omitted from flat Evidence rows",
    );
    check(
      container.querySelector('figcaption span[title="hosted:trace-shot.png"]')?.textContent?.includes("trace-shot.png") ?? false,
      "Evidence still keeps inline image artifacts",
    );

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-open-artifact-tab="art-spec01"]')!.click();
    });
    await flush();
    equal(canvasSnapshot().active, "art-spec01", "clicking hairline artifact row focuses sibling artifact tab");

    await act(async () => {
      root.render(React.createElement(LocaleProvider, null, React.createElement(CanvasDrawer)));
    });
    await flush();
    const backBtn = container.querySelector<HTMLButtonElement>('[data-artifact-back-issue="MOB-101"]');
    check(backBtn !== null, "CanvasDrawer shows ← MOB-101 back chip on linked artifact tab");
    await act(async () => {
      backBtn!.click();
    });
    await flush();
    equal(canvasSnapshot().active, iTabId, "clicking ← MOB-101 chip returns focus to issue tab");

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-issue-ask]")!.click();
    });
    const draft = composerDraftState("comp1");
    check(draft.refs.some((r) => r.kind === "issue" && r.id === "MOB-101"), "Ask about this adds issue ref to composer");

    // Verify unloaded issue renders single Loading issue… notice.
    resources.issue("MOB-999").reset();
    openIssueView({ issue: "MOB-999", project: "mob", title: "Loading check" });
    await act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(IssueViewBody, {
            tabId: issueViewId("MOB-999"),
            view: {
              issue: "MOB-999",
              project: "mob",
              title: "Loading check",
              tab: "overview",
              trayArtifactId: null,
            },
            composerKey: "comp1",
            sheet: false,
            expanded: false,
            canExpand: true,
            onExpand: () => {},
            onClose: closeDrawer,
          }),
        ),
      );
    });
    check(container.querySelector<HTMLButtonElement>("[data-issue-ask]")?.disabled === true, "loading issue is not an actionable source");
    const loadingMatches = container.textContent?.match(/Loading issue/g) ?? [];
    equal(loadingMatches.length, 1, "unloaded issue shows single Loading issue indicator");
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
