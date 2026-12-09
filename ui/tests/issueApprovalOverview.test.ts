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
  const { api, ApiError } = require("../src/lib/api") as typeof import("../src/lib/api");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { locationHref, readLocation, goTo } = require("../src/lib/router") as typeof import("../src/lib/router");
  const { needsApproval } = require("../src/features/projects/work") as typeof import("../src/features/projects/work");
  const { default: Card } = require("../src/features/projects/Card") as typeof import("../src/features/projects/Card");
  const { IssueList } = require("../src/features/projects/Board") as typeof import("../src/features/projects/Board");
  const { IssueApprovalWorkbench } = require("../src/features/issues/IssueApprovalWorkbench") as typeof import("../src/features/issues/IssueApprovalWorkbench");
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
        tab: "overview",
        approvalId: "apr_1f24b2e7-f6b5-48be-882f-3627654091ec",
      },
      "readLocation captures ?approval= on issue route",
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

      assert(reqCalls.includes(pendingReqSummary.id), "fetches ?approval= request even with refs: []");
      assert(gateCalls.some((c) => c.repo === "favcrm/cadence" && c.pr === 2479), "fetches gate for PR from apr_*");
      const tabLabels = Array.from(host.querySelectorAll(".section-nav-link")).map((el) => el.textContent?.trim());
      equal(tabLabels, ["Overview", "Activity", "Evidence"], "adds zero new tabs on IssuePage");
      assert(host.textContent?.includes("Inspect real result"), "Overview renders Inspect real result panel");
      assert(host.textContent?.includes("Owner decision"), "Overview renders Owner decision panel");
      assert(host.textContent?.includes("APR-58F62273"), "Overview shows short approval code");
      assert(host.textContent?.includes("ui/src/features/issues/IssuePage.tsx"), "Overview lists changed files");
      assert(host.textContent?.includes("Verified at 1440x900"), "Overview shows Browser QA excerpt");
      assert(host.textContent?.includes("Standards pass: clean modular UI structure."), "Overview shows review summary");
      assert(!host.textContent?.includes("Assign an owner before starting work."), "suppresses misleading unassigned message");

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

      // 4. Clean 404 / 501 degradation
      for (const status of [404, 501] as const) {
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
        body: "Design review",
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
      assert(host.textContent?.includes("Inspect real result"), "deliverable mode renders Inspect real result");
      assert(host.textContent?.includes("New checkout flow visual deck"), "deliverable mode renders summary");
      assert(host.textContent?.includes("checkout-v2.png"), "deliverable mode lists artifact");
      assert(host.querySelector("img.iaw-artifact-img") !== null, "image deliverable renders preview img");
    } finally {
      api.issue = origIssue;
      api.projects = origProjects;
      api.history = origHistory;
      api.approvalRequest = origReq;
      api.approvalGate = origGate;
      api.rejectApprovalRequest = origReject;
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
