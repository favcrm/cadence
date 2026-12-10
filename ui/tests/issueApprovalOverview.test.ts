/**
 * CAD-3116: Phase-aware Issue Approval Overview, `?approval=` routing, and badge-only Projects indicators.
 */
import type { ApproveCardView, HostedApprovalRequest } from "../src/lib/api";
import type { IssueTab } from "../src/features/issues/model";
import type { IssueCard, IssueDetail } from "../src/lib/types";

export {};
declare function require(name: string): any;
declare const process: { exit(code?: number): never };

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`issueApprovalOverview: ${msg}`);
}

function equal(actual: unknown, expected: unknown, msg: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`issueApprovalOverview (${msg}): expected ${e}, got ${a}`);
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
    "localStorage",
    "sessionStorage",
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
    if (id === "react-markdown") {
      return {
        __esModule: true,
        default: ({ children }: { children?: unknown }) => children ?? null,
        defaultUrlTransform: (url: string) => url,
      };
    }
    if (id === "remark-gfm") return { __esModule: true, default: () => undefined };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const { api, ApiError } = require("../src/lib/api") as typeof import("../src/lib/api");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { locationHref, readLocation, goTo } = require("../src/lib/router") as typeof import("../src/lib/router");
  const { needsApproval } = require("../src/features/projects/work") as typeof import("../src/features/projects/work");
  const { default: Card } = require("../src/features/projects/Card") as typeof import("../src/features/projects/Card");
  const { IssueList } = require("../src/features/projects/Board") as typeof import("../src/features/projects/Board");
  const { IssueApprovalWorkbench } = require("../src/features/issues/IssueApprovalWorkbench") as typeof import("../src/features/issues/IssueApprovalWorkbench");
  const { IssuePageSkeleton } = require("../src/features/issues/IssueSkeleton") as typeof import("../src/features/issues/IssueSkeleton");
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const { default: IssuePage } = require("../src/features/issues/IssuePage") as typeof import("../src/features/issues/IssuePage");

  const flush = () =>
    React.act(async () => {
      await new Promise((r) => setTimeout(r, 0));
      await new Promise((r) => setTimeout(r, 0));
      await new Promise((r) => setTimeout(r, 0));
    });

  // 1. Router `?approval=` parsing, tab-switch preservation, and strip-on-leave
  {
    const search = "?approval=apr_1f24b2e7-f6b5-48be-882f-3627654091ec";
    const loc = readLocation("/projects/cadence/issues/CAD-3108", search);
    equal(
      loc.route,
      {
        screen: "issue",
        project: "cadence",
        id: "CAD-3108",
        tab: "approve",
        approvalId: "apr_1f24b2e7-f6b5-48be-882f-3627654091ec",
      },
      "readLocation defaults ?approval= to Review & Approve tab",
    );
    const overviewHref = locationHref(
      { ...loc, route: { ...loc.route, tab: "overview" } as typeof loc.route },
      search,
      loc.route,
    );
    equal(
      overviewHref,
      "/projects/cadence/issues/CAD-3108?tab=overview&approval=apr_1f24b2e7-f6b5-48be-882f-3627654091ec",
      "switching to overview keeps ?tab=overview and ?approval=",
    );
    const overviewLoc = readLocation("/projects/cadence/issues/CAD-3108", overviewHref.slice(overviewHref.indexOf("?")));
    equal(
      overviewLoc.route.screen === "issue" ? overviewLoc.route.tab : null,
      "overview",
      "explicit ?tab=overview overrides ?approval= default",
    );
    equal(
      locationHref({ ...loc, route: { ...loc.route, tab: "activity" } as typeof loc.route }, search, loc.route),
      "/projects/cadence/issues/CAD-3108?tab=activity&approval=apr_1f24b2e7-f6b5-48be-882f-3627654091ec",
      "tab switch preserves ?approval=",
    );
    equal(
      locationHref(goTo(loc, { screen: "projects", slug: "cadence", section: "issues" }), search, loc.route),
      "/projects/cadence/issues?view=list",
      "leaving issue strips ?approval=",
    );
  }

  const baseCard = (over: Partial<IssueCard> = {}): IssueCard => ({
    id: "CAD-3108",
    project: "cadence",
    title: "Normal task",
    status: "backlog",
    status_source: "file",
    priority: "P2",
    blocked_by: [],
    relates: [],
    refs: [],
    container: false,
    ready: true,
    blocked: false,
    created: "2026-12-01T00:00:00Z",
    rev: "r1",
    counts: { comments: 0, artifacts: 0, refs: 0 },
    paths: [],
    tags: [],
    work: { type: "task", type_source: "implicit", weight: 1 },
    checks: { done: 0, total: 0 },
    ...over,
  });

  const pendingReqSummary = {
    id: "apr_1f24b2e7-f6b5-48be-882f-3627654091ec",
    short_code: "APR-58F62273",
    repo: "favcrm/cadence",
    pr: 2479,
    head: "84a38ee320d09419dad1a12a82709f61b3c9e1d0",
    summary: "Merge PR #2479 after Browser QA & checks pass",
    created_at: 1796780000,
    expires_at: 1796866400,
  };

  // 2. Badge-only Projects indicator on Card & IssueList with zero extra buttons
  assert(needsApproval(baseCard({ pending_approval: pendingReqSummary })), "pending_approval needs approval");
  assert(
    needsApproval(baseCard({ deliverable: { version: 1, status: "pending", summary: "v1 deck", submitted_at: "2026-12-09T00:00:00Z", submitted_by: "agent_designer" } })),
    "deliverable pending needs approval",
  );
  assert(
    !needsApproval(baseCard({ deliverable: { version: 1, status: "approved", summary: "done", submitted_at: "2026-12-09T00:00:00Z", submitted_by: "agent_designer" } })),
    "approved deliverable does not need approval",
  );
  assert(!needsApproval(baseCard()), "normal backlog card does not need approval");

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  try {
    const noop = () => {};
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(Card, {
            issue: baseCard({ id: "CAD-1" }),
            busyBy: [],
            canDrag: false,
            onOpen: noop,
          }),
        ),
      );
    });
    const normalButtons = host.querySelectorAll("button").length;
    assert(!host.textContent?.includes("Needs approval"), "normal Card hides Needs approval");

    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(Card, {
            issue: baseCard({ id: "CAD-3108", status: "review", pending_approval: pendingReqSummary }),
            busyBy: [],
            canDrag: false,
            onOpen: noop,
          }),
        ),
      );
    });
    assert(host.textContent?.includes("Needs approval"), "pending Card shows Needs approval badge");
    equal(host.querySelectorAll("button").length, normalButtons, "pending Card adds zero extra buttons");

    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(IssueList, {
            issues: [
              baseCard({ id: "CAD-3108", status: "review" }),
              baseCard({ id: "CAD-3120", status: "review" }),
              baseCard({ id: "CAD-3121", status: "backlog" }),
            ],
            project: "cadence",
            onOpen: noop,
            trackerEmpty: false,
          }),
        ),
      );
    });
    const baselineListButtons = host.querySelectorAll("button").length;

    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(IssueList, {
            issues: [
              baseCard({ id: "CAD-3108", status: "review", pending_approval: pendingReqSummary }),
              baseCard({
                id: "CAD-3120",
                status: "review",
                deliverable: {
                  version: 2,
                  status: "in_review",
                  summary: "Brand deck",
                  submitted_at: "2026-12-09T00:00:00Z",
                  submitted_by: "agent_designer",
                },
              }),
              baseCard({ id: "CAD-3121", status: "backlog" }),
            ],
            project: "cadence",
            onOpen: noop,
            trackerEmpty: false,
          }),
        ),
      );
    });
    equal(host.querySelectorAll(".badge-approval").length, 4, "IssueList shows Needs approval badges in mobile + table views");
    equal(host.querySelectorAll("button").length, baselineListButtons, "IssueList adds zero extra approval buttons");

    // 3. IssueApprovalWorkbench + IssuePage on CAD-3108 (`refs: []`, `projectRepos: []`)
    const reqObj: HostedApprovalRequest = {
      ...pendingReqSummary,
      project: "cadence",
      issue: "CAD-3108",
      actions: ["approve", "enqueue"],
      requested_by: "agent_worker",
      state: "pending",
      decided_at: null,
      decided_by: null,
    };

    const gateCard: ApproveCardView = {
      ok: true,
      project: "cadence",
      issue: "CAD-3108",
      repo: "favcrm/cadence",
      pr: 2479,
      title: "CAD-3108: improve delivery UX",
      pr_url: "https://github.com/favcrm/cadence/pull/2479",
      state: "ready",
      headline: "Ready for approval",
      progress_stage: "checks",
      can_approve_and_merge: true,
      can_revoke: false,
      can_send_back: true,
      step_up_fresh: true,
      checklist: [
        { id: "ci", label: "CI checks", status: "pass", summary: "All required checks passed" },
        { id: "rev", label: "Independent reviews", status: "pass", summary: "standards & spec passed" },
      ],
      details: {
        head_sha: pendingReqSummary.head,
        base_ref: "main",
        base_sha: "0".repeat(40),
        merge_base_sha: "0".repeat(40),
        delivery_class: "strict",
        policy_digest: "sha256:abc",
        approval_kind: null,
        approval_id: null,
        evidence_id: null,
        reasons: [],
        check_proofs: [
          {
            context: "build-and-test",
            workflow_path: ".github/workflows/ci.yml",
            run_url: "https://github.com/favcrm/cadence/actions/runs/1",
          },
        ],
        counted_verdicts: [
          {
            kind: "standards",
            note_id: "pnote_1",
            github_login: "std-bot",
            identity_source: "assigned-review",
            risk: "auto",
            summary: "Standards pass: clean modular UI structure.",
          },
        ],
        pr_body_excerpt: "Implements inline approval workbench without adding tabs.",
        changed_files: [{ path: "ui/src/features/issues/IssuePage.tsx", status: "M" }],
        changed_lines: 48,
        browser_qa_excerpt: {
          author: "qa-bot",
          url: "https://github.com/favcrm/cadence/pull/2479#issuecomment-1",
          body: "Verified at 1440x900 and 390x844 with zero errors.",
        },
      },
    };

    const cad3108Detail: IssueDetail = {
      ...baseCard({ id: "CAD-3108", status: "review", pending_approval: null }),
      frontmatter: {},
      body: "Improve approval handling",
      path: "issues/CAD-3108.md",
      links: { children: [], blocked_by: [], blocks: [], relates: [], duplicates: [] },
      comments: [],
      notes_chain: [],
      artifacts: [],
      activity: [],
    };

    const origIssue = api.issue;
    const origProjects = api.projects;
    const origHistory = api.history;
    const origReq = api.approvalRequest;
    const origGate = api.approvalGate;
    const origReject = api.rejectApprovalRequest;
    const origSendBack = api.sendBackApproval;

    const reqCalls: string[] = [];
    const gateCalls: Array<{ repo: string; pr: number }> = [];
    const rejectCalls: Array<{ id: string; reason?: string }> = [];

    api.issue = async () => cad3108Detail;
    api.projects = async () => ({
      projects: [{ key: "cadence", name: "Cadence", prefix: "CAD", components: [], repos: [], issues: 1 }],
    });
    api.history = async () => ({ id: "CAD-3108", history: [] });
    api.approvalRequest = async (id: string) => {
      reqCalls.push(id);
      return { ok: true, request: reqObj };
    };
    api.approvalGate = async (repo: string, pr: number) => {
      gateCalls.push({ repo, pr });
      return gateCard;
    };
    api.rejectApprovalRequest = async (id: string, reason?: string) => {
      rejectCalls.push({ id, reason });
      return { ok: true, request: { ...reqObj, state: "rejected" } };
    };

    try {
      // 3a. Overview keeps workspace calm with a link callout to Review & Approve
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssuePage, {
              project: "cadence",
              id: "CAD-3108",
              tab: "overview",
              approvalId: pendingReqSummary.id,
              tabHref: (tab: IssueTab) => `/projects/cadence/issues/CAD-3108?tab=${tab}`,
              issues: [baseCard({ id: "CAD-3108", status: "review" })],
              agents: null,
              readOnly: false,
              writeBlock: null,
              kickoffBlock: null,
              hosted: true,
              managedFiles: undefined,
              projectRepos: [],
              onWrite: noop,
              onError: noop,
              onOpen: noop,
              planHref: "/projects/cadence",
              onToast: noop,
            }),
          ),
        );
      });
      await flush();
      assert(host.querySelector(".issue-next-action-card") !== null, "Overview renders unified Next Action callout card when approval is active");
      assert(host.textContent?.includes("Open Review & Approve"), "Overview links to Review & Approve tab");
      assert(host.querySelector(".iaw-workbench") === null, "Overview no longer renders full workbench inline");

      // 3b. Dedicated Review & Approve tab renders Step 1 (evidence) -> Step 2 (decision)
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssuePage, {
              project: "cadence",
              id: "CAD-3108",
              tab: "approve",
              approvalId: pendingReqSummary.id,
              tabHref: (tab: IssueTab) => `/projects/cadence/issues/CAD-3108?tab=${tab}`,
              issues: [baseCard({ id: "CAD-3108", status: "review" })],
              agents: null,
              readOnly: false,
              writeBlock: null,
              kickoffBlock: null,
              hosted: true,
              managedFiles: undefined,
              projectRepos: [],
              onWrite: noop,
              onError: noop,
              onOpen: noop,
              planHref: "/projects/cadence",
              onToast: noop,
            }),
          ),
        );
      });
      await flush();

      assert(reqCalls.includes(pendingReqSummary.id), "fetches ?approval= request even with refs: []");
      assert(gateCalls.some((c) => c.repo === "favcrm/cadence" && c.pr === 2479), "fetches gate for PR from apr_*");
      const tabTexts = Array.from(host.querySelectorAll(".section-nav-link")).map((el) => el.textContent?.trim() ?? "");
      assert(tabTexts.some((txt) => txt.startsWith("Review & Approve")), "renders Review & Approve tab");
      assert(tabTexts.some((txt) => txt.startsWith("Files & Links")), "renames Evidence tab to Files & Links");
      assert(host.querySelector(".iaw-layout") !== null, "Review & Approve renders 2-column workbench layout");
      assert(host.querySelector(".iaw-evidence") !== null, "Review & Approve renders left evidence canvas");
      assert(host.querySelector(".iaw-rail") !== null, "Review & Approve renders right decision rail");
      assert(host.querySelector(".iaw-impact-strip") !== null, "Review & Approve renders 4-cell impact strip");
      assert(host.querySelector("aside.issue-context") === null, "Review & Approve reclaims outer Fields/Relations rail");
      assert(host.querySelector(".iaw-quiet-disclosure") !== null, "Fields/Relations collapse inside quiet disclosure");
      assert(host.textContent?.includes("Protected review"), "maps strict delivery class to Protected review");
      assert(host.textContent?.includes("Standards review"), "maps verdict kind to human-readable review title");
      assert(!host.querySelector(".iaw-acc-trigger")?.textContent?.includes("Risk:"), "collapsed review header omits raw Risk badge");
      assert(host.textContent?.includes("APR-58F62273"), "Review & Approve shows short approval code");
      assert(host.textContent?.includes("ui/src/features/issues/IssuePage.tsx"), "Review & Approve lists changed files");
      assert(host.textContent?.includes("Verified at 1440x900"), "Review & Approve shows Browser QA excerpt");
      assert(host.textContent?.includes("Standards pass: clean modular UI structure."), "Review & Approve shows review summary");
      const revAccTrigger = Array.from(host.querySelectorAll(".iaw-acc-trigger")).find((b) =>
        b.textContent?.includes("Standards review"),
      ) as HTMLButtonElement | undefined;
      assert(revAccTrigger !== undefined, "Standards review accordion trigger exists");
      equal(revAccTrigger.getAttribute("aria-expanded"), "false", "review accordion starts collapsed");
      await React.act(async () => {
        revAccTrigger.click();
      });
      equal(revAccTrigger.getAttribute("aria-expanded"), "true", "review accordion expands on click");
      assert(host.querySelector(".iaw-acc-body")?.textContent?.includes("std-bot"), "expanded review body shows reviewer metadata");
      equal(host.querySelectorAll("select").length, 0, "IssuePage renders zero native <select> elements");

      // Click Reject request -> Confirm reject
      const rejectBtn = Array.from(host.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Reject request"),
      );
      assert(rejectBtn instanceof HTMLElement, "Reject request button visible for pending request");
      await React.act(async () => {
        (rejectBtn as HTMLButtonElement).click();
      });
      const confirmRejectBtn = Array.from(host.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Confirm reject"),
      );
      assert(confirmRejectBtn instanceof HTMLElement, "Confirm reject button opens cleanly");
      await React.act(async () => {
        (confirmRejectBtn as HTMLButtonElement).click();
      });
      await flush();
      equal(rejectCalls.length, 1, "submits POST /api/approvals/requests/:id/reject");

      // 4. Clean 404 / 501 degradation & loading skeleton while request in flight
      for (const status of [404, 501] as const) {
        resetPrivateSession();
        allowPrivateReads();
        api.approvalRequest = async () => {
          throw new ApiError("missing", status, { code: status === 404 ? "not_found" : "not_implemented" });
        };
        await React.act(async () => {
          root.render(
            React.createElement(
              LocaleProvider,
              null,
              React.createElement(IssueApprovalWorkbench, {
                key: String(status),
                detail: cad3108Detail,
                approvalId: pendingReqSummary.id,
                hosted: true,
                readOnly: false,
                onUpdated: noop,
                onRefresh: noop,
              }),
            ),
          );
        });
        await flush();
        assert(
          host.textContent?.includes(status === 404 ? "not found or has expired" : "not supported"),
          `degrades cleanly on ${status}`,
        );
      }

      // 4b. Renders ApprovalWorkbenchSkeleton (never blank fallback) while request is pending
      resetPrivateSession();
      allowPrivateReads();
      let resolvePendingReq!: (val: { ok: true; request: HostedApprovalRequest }) => void;
      api.approvalRequest = () =>
        new Promise<{ ok: true; request: HostedApprovalRequest }>((resolve) => {
          resolvePendingReq = resolve;
        });
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssueApprovalWorkbench, {
              key: "pending-skel",
              detail: cad3108Detail,
              approvalId: pendingReqSummary.id,
              hosted: true,
              readOnly: false,
              onUpdated: noop,
              onRefresh: noop,
            }),
          ),
        );
      });
      await flush();
      assert(
        host.querySelector('[role="status"]') !== null,
        "renders ApprovalWorkbenchSkeleton while approvalRequest is in flight",
      );
      await React.act(async () => {
        resolvePendingReq({ ok: true, request: reqObj });
      });
      await flush();

      // 5. Deliverable mode (design / proposal asset without PR)
      const delivDetail: IssueDetail = {
        ...baseCard({
          id: "CAD-3120",
          status: "review",
          deliverable: {
            version: 2,
            status: "pending",
            summary: "New checkout flow visual deck",
            artifact: "checkout-v2.png",
            submitted_at: "2026-12-09T00:00:00Z",
            submitted_by: "agent_designer",
          },
        }),
        frontmatter: {},
        body: "Design review\n\n## Acceptance\n- [x] Mobile checkout spacing verified\n- [ ] Copy client sign-off link",
        path: "issues/CAD-3120.md",
        links: { children: [], blocked_by: [], blocks: [], relates: [], duplicates: [] },
        comments: [],
        notes_chain: [],
        artifacts: [
          { name: "checkout-v2.png", size: 204800 },
          { name: "spec.pdf", size: 51200 },
        ],
        activity: [],
      };
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssueApprovalWorkbench, {
              detail: delivDetail,
              approvalId: null,
              hosted: true,
              readOnly: false,
              onUpdated: noop,
              onRefresh: noop,
            }),
          ),
        );
      });
      await flush();
      assert(host.querySelector(".iaw-layout") !== null, "deliverable mode renders 2-column workbench");
      assert(host.querySelector(".iaw-impact-strip") !== null, "deliverable mode renders impact strip");
      assert(host.textContent?.includes("New checkout flow visual deck"), "deliverable mode renders summary");
      assert(host.textContent?.includes("checkout-v2.png"), "deliverable mode lists artifact");
      assert(host.querySelector("img.iaw-artifact-img") !== null, "image deliverable renders preview img");
      assert(host.textContent?.includes("Acceptance criteria"), "deliverable mode surfaces acceptance criteria");
      assert(host.textContent?.includes("Mobile checkout spacing verified"), "deliverable mode renders acceptance item");

      // 6. Non-code Marketing/Project ticket hides Pull request tab + Activity suppresses 501 history banner
      const mktDetail: IssueDetail = {
        ...delivDetail,
        id: "MKT-142",
        project: "marketing",
        refs: [{ kind: "url", url: "https://preview.simplebuild.site/campaign-v2", label: "Campaign landing page" }],
        activity: Array.from({ length: 5 }, (_, idx) => ({
          kind: "comment" as const,
          author: `member-${idx}`,
          at: `2026-12-0${idx + 1}T10:00:00Z`,
          body: `Campaign update #${idx + 1}`,
        })),
      };
      api.issue = async () => mktDetail;
      api.history = async () => {
        throw new ApiError("not implemented", 501, { code: "not_implemented" });
      };
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssuePage, {
              project: "marketing",
              id: "MKT-142",
              tab: "activity",
              approvalId: null,
              tabHref: (tab: IssueTab) => `/projects/marketing/issues/MKT-142?tab=${tab}`,
              issues: [baseCard({ id: "MKT-142", project: "marketing", status: "review" })],
              agents: null,
              readOnly: false,
              writeBlock: null,
              kickoffBlock: null,
              hosted: true,
              managedFiles: undefined,
              projectRepos: [],
              onWrite: noop,
              onError: noop,
              onOpen: noop,
              planHref: "/projects/marketing",
              onToast: noop,
            }),
          ),
        );
      });
      await flush();
      const mktTabs = Array.from(host.querySelectorAll(".section-nav-link")).map((el) => el.textContent?.trim() ?? "");
      assert(!mktTabs.some((txt) => txt.includes("Pull request")), "non-code ticket hides Pull request tab");
      assert(host.querySelector('[data-testid="activity-pinned-latest"]') !== null, "Activity pins latest update when >= 5 rows");
      assert(!host.textContent?.includes("History could not be loaded"), "Activity suppresses 501 history error banner");
      equal(host.querySelectorAll("select").length, 0, "Activity renders zero native <select> elements");

      // 7. Layout-matched IssuePageSkeleton across tabs + seeded card tags
      for (const skTab of ["overview", "approve", "activity", "evidence"] as const) {
        await React.act(async () => {
          root.render(
            React.createElement(
              LocaleProvider,
              null,
              React.createElement(IssuePageSkeleton, {
                id: "CAD-3108",
                project: "cadence",
                card: baseCard({
                  id: "CAD-3108",
                  status: "review",
                  tags: ["ux", "delivery"],
                  pending_approval: pendingReqSummary,
                }),
                hosted: true,
                tab: skTab,
              }),
            ),
          );
        });
        assert(host.textContent?.includes("#ux"), `IssuePageSkeleton(${skTab}) preserves seeded tags`);
        assert(host.textContent?.includes("Loading issue…"), `IssuePageSkeleton(${skTab}) preserves sr-only loading status`);
        equal(host.querySelector(".iaw-layout") !== null, skTab === "approve", `IssuePageSkeleton(${skTab}) renders .iaw-layout only on approve tab`);
        equal(host.querySelector("aside.issue-context") === null, skTab === "approve", `IssuePageSkeleton(${skTab}) omits outer aside on approve tab`);
        equal(host.querySelectorAll("select").length, 0, `IssuePageSkeleton(${skTab}) renders zero native selects`);
      }

      // 8. Legacy hosted Send back single-owner refresh (settled cache = 1 GET; in-flight GET = 1 trailing GET)
      const legacyGateCard: ApproveCardView = { ...gateCard };
      delete (legacyGateCard as { managed_review?: unknown }).managed_review;
      const issueCalls: string[] = [];
      let pendingPreMutationResolve: ((d: IssueDetail) => void) | null = null;
      api.issue = async (issueId: string) => {
        issueCalls.push(issueId);
        return cad3108Detail;
      };
      api.approvalRequest = async () => ({ ok: true, request: reqObj });
      api.approvalGate = async () => legacyGateCard;
      api.sendBackApproval = async () => ({
        ok: true,
        state: "sent_back",
        issue: "CAD-3108",
        ticket: cad3108Detail,
        outcome: "stopped",
      });

      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssueApprovalWorkbench, {
              detail: cad3108Detail,
              approvalId: pendingReqSummary.id,
              hosted: true,
              readOnly: false,
              onUpdated: noop,
              onRefresh: () => void resources.issue(cad3108Detail.id).invalidate(),
            }),
          ),
        );
      });
      await flush();

      // Prime resource cache so settled-cache Send back can be measured cleanly
      await React.act(async () => {
        await resources.issue("CAD-3108").refresh();
      });
      const beforeSettledCount = issueCalls.length;
      const sendBackToggle = Array.from(host.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Send back…"),
      );
      assert(sendBackToggle instanceof HTMLElement, "Send back toggle button visible");
      await React.act(async () => {
        (sendBackToggle as HTMLButtonElement).click();
      });
      const textarea = host.querySelector('textarea[placeholder*="What should change"]') as HTMLTextAreaElement | null;
      assert(textarea !== null, "Send back reason textarea opens");
      await React.act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
        setter?.call(textarea, "Tighten skeleton alignment");
        textarea!.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const sendBackSubmit = Array.from(host.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Send back",
      );
      assert(sendBackSubmit instanceof HTMLElement, "Send back submit button visible");
      await React.act(async () => {
        (sendBackSubmit as HTMLButtonElement).click();
      });
      await flush();
      equal(
        issueCalls.length - beforeSettledCount,
        1,
        "settled-cache Send back fires exactly 1 GET /api/issues/:id",
      );

      // In-flight pre-mutation GET triggers 1 trailing post-write GET
      api.issue = (issueId: string) =>
        new Promise<IssueDetail>((resolve) => {
          issueCalls.push(issueId);
          pendingPreMutationResolve = resolve;
        });
      const inFlightRead = resources.issue("CAD-3108").refresh();
      const beforeInFlightSendBack = issueCalls.length;
      await React.act(async () => {
        (sendBackToggle as HTMLButtonElement).click();
      });
      const textarea2 = host.querySelector('textarea[placeholder*="What should change"]') as HTMLTextAreaElement | null;
      await React.act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
        setter?.call(textarea2, "Trailing read verification");
        textarea2!.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const sendBackSubmit2 = Array.from(host.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Send back",
      );
      await React.act(async () => {
        (sendBackSubmit2 as HTMLButtonElement).click();
      });
      await flush();
      // Swap api.issue back for the trailing read, then resolve the stale pre-mutation GET
      api.issue = async (issueId: string) => {
        issueCalls.push(issueId);
        return cad3108Detail;
      };
      await React.act(async () => {
        pendingPreMutationResolve?.(cad3108Detail);
        await inFlightRead;
      });
      await flush();
      equal(
        issueCalls.length - beforeInFlightSendBack,
        1,
        "Send back while pre-mutation GET is in flight schedules exactly 1 trailing post-write GET",
      );

      // 9. Refactored Overview cards, Right Rail (Properties / Readiness / Relations), PR badge, and hidden Dispatch on done
      const refactoredPrDetail: IssueDetail = {
        ...cad3108Detail,
        id: "CAD-3150",
        status: "doing",
        body: "Overview brief prose.\n\n## Acceptance\n- [x] First verified item\n- [ ] Pending item\n",
        refs: [{ kind: "pr", url: "https://github.com/favcrm/cadence/pull/2520", label: "PR #2520" }],
        pending_approval: null,
        links: {
          parent: { id: "CAD-75", title: "Parent epic", status: "doing", missing: false },
          children: [],
          blocked_by: [],
          blocks: [],
          relates: [],
          duplicates: [],
        },
      };
      api.issue = async (issueId: string) =>
        issueId === "CAD-3150-DONE"
          ? { ...refactoredPrDetail, id: "CAD-3150-DONE", status: "done" }
          : refactoredPrDetail;
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssuePage, {
              project: "cadence",
              id: "CAD-3150",
              tab: "overview",
              tabHref: (tab) => `/projects/cadence/issues/CAD-3150?tab=${tab}`,
              issues: [],
              agents: { agents: [], profiles: [{ id: "coder", alias: "coder", role: "engineer" }] } as never,
              readOnly: false,
              writeBlock: null,
              kickoffBlock: null,
              hosted: true,
              canLocalDispatch: true,
              projectRepos: [{ name: "cadence" }],
              planHref: "/projects/cadence",
              onWrite: noop,
              onError: noop,
              onOpen: noop,
              onToast: noop,
            }),
          ),
        );
      });
      await flush();

      const ovText = host.textContent ?? "";
      assert(ovText.includes("Brief & Scope"), "Overview renders Brief & Scope card");
      assert(ovText.includes("Overview brief prose."), "Brief & Scope renders prose without Acceptance heading");
      assert(ovText.includes("Acceptance checklist"), "Overview renders Acceptance checklist card");
      assert(ovText.includes("1 / 2"), "Acceptance checklist shows checked/total progress");
      assert(ovText.includes("Properties"), "Right rail renders Properties card");
      assert(ovText.includes("Readiness"), "Right rail renders Readiness card");
      assert(ovText.includes("Relations"), "Right rail renders Relations card");
      assert(host.querySelector('aside form') === null, "Relations hides link form behind + Add toggle by default");
      assert(
        Array.from(host.querySelectorAll(".section-nav-link")).some(
          (el) => el.textContent?.includes("Pull request") && el.textContent?.includes("#2520"),
        ),
        "Pull request tab shows short #2520 badge",
      );
      assert(
        Array.from(host.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Dispatch"),
        "Open doing issue renders Dispatch when profiles/local dispatch exist",
      );
      equal(host.querySelectorAll("select").length, 0, "Refactored Overview renders zero native <select>");

      // Closed done ticket hides Dispatch button
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(IssuePage, {
              project: "cadence",
              id: "CAD-3150-DONE",
              tab: "overview",
              tabHref: (tab) => `/projects/cadence/issues/CAD-3150-DONE?tab=${tab}`,
              issues: [],
              agents: { agents: [], profiles: [{ id: "coder", alias: "coder", role: "engineer" }] } as never,
              readOnly: false,
              writeBlock: null,
              kickoffBlock: null,
              hosted: true,
              canLocalDispatch: true,
              projectRepos: [{ name: "cadence" }],
              planHref: "/projects/cadence",
              onWrite: noop,
              onError: noop,
              onOpen: noop,
              onToast: noop,
            }),
          ),
        );
      });
      await flush();
      assert(
        !Array.from(host.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Dispatch"),
        "Closed done ticket hides Dispatch button",
      );
    } finally {
      api.issue = origIssue;
      api.projects = origProjects;
      api.history = origHistory;
      api.approvalRequest = origReq;
      api.approvalGate = origGate;
      api.rejectApprovalRequest = origReject;
      api.sendBackApproval = origSendBack;
    }
  } finally {
    root.unmount();
    host.remove();
  }
  console.log("issueApprovalOverview: all checks passed");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
