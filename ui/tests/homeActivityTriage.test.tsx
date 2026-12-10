import { streamFixture } from "./streamFixture";
export {};

/**
 * CAD-3152: Right-panel Activity triage filters, app-grouped Pending approval,
 * inline StagedApprovalCard preview + quick actions, and readable blocked/error titles.
 */
import type { Overview } from "../src/lib/types";
import type { ResourceState } from "../src/lib/cache";

declare function require(name: string): any;

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/", width: 1280, height: 900 });
  Object.defineProperty(win, "innerWidth", { value: 1280, configurable: true, writable: true });
  for (const name of [
    "window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement",
    "HTMLSelectElement", "HTMLTextAreaElement", "SVGElement", "navigator",
    "MutationObserver", "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent",
    "location", "history", "sessionStorage",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
  }
  Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const RailWithDetail = (require("./railHarness") as typeof import("./railHarness")).default;
  const { homeDecisions, useDecisions } = require("../src/features/decisions/useDecisions") as typeof import("../src/features/decisions/useDecisions");
  const { resetTodoLocal, useHomeCount } = require("../src/features/home/todoLocal") as typeof import("../src/features/home/todoLocal");
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const { useResource } = require("../src/lib/useResource") as typeof import("../src/lib/useResource");
  resetPrivateSession();
  allowPrivateReads();

  let stagedRows: unknown[] = [];
  let agentsReply: unknown = { agents: [], by_issue: {} };
  let postHandler: ((path: string, body: unknown) => { status: number; body: unknown } | null) | null = null;
  const posts: { path: string; body: unknown }[] = [];
  const json = (v: unknown, status = 200) =>
    new Response(JSON.stringify(v), { status, headers: { "Content-Type": "application/json" } });

  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = new URL(String(input), "http://localhost");
    if (url.pathname.endsWith("/stream")) return streamFixture(url.href);
    if ((init?.method ?? "GET") === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}"));
      posts.push({ path: url.pathname, body });
      const custom = postHandler?.(url.pathname, body);
      if (custom) return json(custom.body, custom.status);
      return json({ status: "ok" });
    }
    if (url.pathname === "/api/assist/actions") {
      return json({ external_approval_receipts: true, actions: stagedRows });
    }
    if (url.pathname === "/api/agents") return json(agentsReply);
    if (url.pathname.startsWith("/api/agents/")) return json({ updates: [], tasks: [] });
    if (url.pathname.startsWith("/api/threads/")) return json({ entries: [] });
    return json({});
  }) as typeof fetch;

  const flush = () => React.act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
  const tick = () => React.act(async () => { await new Promise((resolve) => setTimeout(resolve, 12)); });
  async function settle(check: () => void) {
    for (let i = 0; i < 80; i++) {
      await flush();
      await tick();
      try { check(); return; } catch { /* keep polling */ }
    }
    await flush();
    check();
  }
  async function click(element: Element | undefined | null) {
    assert(element, "click target exists");
    await React.act(async () => { element.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
    await flush();
  }
  const buttons = (scope: ParentNode) => Array.from(scope.querySelectorAll("button")) as HTMLButtonElement[];
  const labelled = (scope: ParentNode, text: string) => buttons(scope).find((b) => b.textContent?.trim() === text);

  function Badge({ needs, ovExtra }: { needs: unknown[]; ovExtra?: Record<string, unknown> }) {
    const stagedCount = useDecisions(true).pending.length;
    const feedItems = useResource(resources.agents).data?.feed_items;
    return React.createElement(
      "span",
      { "data-badge": true },
      String(useHomeCount(needs as never, stagedCount, ovExtra as never, undefined, feedItems)),
    );
  }

  const AGO = 60_000;
  const now = Date.now();
  const gmailSendId = "aa0123456789abcdef0123456789abcd";
  const gmailSend2Id = "dd0123456789abcdef0123456789abcd";
  const shareReqId = "cc0123456789abcdef0123456789abcd";

  const makeConnectedSend = (id: string, title: string, toolkit: string, toolkitLabel: string, extra: Record<string, unknown> = {}) => ({
    id,
    tool: "connected_effect",
    status: "pending",
    createdAt: now - AGO,
    externalApprovalReceipts: true,
    input: {
      slug: toolkit === "gmail" ? "GMAIL_SEND_EMAIL" : "SLACK_POST_MESSAGE",
      toolkit,
      account: toolkit === "gmail" ? "alex@example.com" : "#ops-alerts",
      connection_id: `conn-${toolkit}`,
      effect: "send",
      args: JSON.stringify({ to: "ops@example.com", subject: title, body: "Ready to proceed." }),
      preview: {
        kind: toolkit === "gmail" ? "email" : "message",
        toolkit_label: toolkitLabel,
        account: toolkit === "gmail" ? "alex@example.com" : "#ops-alerts",
        title,
        fields: [
          { role: "recipient", label: "To", value: toolkit === "gmail" ? "ops@example.com" : "#ops-alerts" },
          { role: "subject", label: "Subject", value: title },
        ],
      },
    },
    ...extra,
  });

  const makeConsentRow = (id: string) => ({
    id,
    tool: "app_call",
    status: "pending",
    createdAt: now - AGO,
    title: "Publish billing configuration",
    reason: "Push billing mode changes live",
    changes: [{ field: "mode", label: "Billing mode", kind: "changed", before: "draft", after: "live" }],
    changes_complete: true,
    consent: { Scope: "Confirm pushing live billing changes" },
    args: { mode: "live" },
  });

  const renderRail = async (
    needs: unknown[],
    readOnly = false,
    highlightApprovals = 0,
    ovExtra?: Record<string, unknown>,
  ) => {
    resetTodoLocal();
    homeDecisions.resetDecisions();
    posts.length = 0;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const overview = { status: "ok", inFlight: false, error: null, asOf: Date.now(), data: { needs_me: needs, ...ovExtra } } as unknown as ResourceState<Overview>;
    const mount = async (nextNeeds: unknown[], ro = readOnly, hi = highlightApprovals, nextExtra = ovExtra) => {
      const ov = { status: "ok", inFlight: false, error: null, asOf: Date.now(), data: { needs_me: nextNeeds, ...nextExtra } } as unknown as ResourceState<Overview>;
      await React.act(async () => {
        root.render(
          React.createElement(
            React.Fragment,
            null,
            React.createElement(Badge, { needs: nextNeeds, ovExtra: nextExtra }),
            React.createElement(RailWithDetail, {
              overview: ov,
              decisions: true,
              readOnly: ro,
              highlightApprovals: hi,
              onOpenIssue: () => {},
            }),
          ),
        );
      });
    };
    await mount(needs);
    return {
      host,
      overview,
      update: mount,
      badge: () => Number(host.querySelector("[data-badge]")?.textContent ?? "-1"),
      async done() {
        await React.act(async () => { root.unmount(); });
        host.remove();
      },
    };
  };

  // ---- 1. Triage filter chips appear for >=2 categories, filter rail items without changing useHomeCount, and fall back when cleared ----
  {
    stagedRows = [
      makeConnectedSend(gmailSendId, "Send launch update", "gmail", "Gmail"),
    ];
    agentsReply = { agents: [], by_issue: {} };
    await resources.agents.refresh();

    const needs = [
      {
        kind: "question",
        audience: "operator",
        title: "Choose deployment window",
        age: 120,
        project: "demo",
        command: "cadence x",
        subject: { kind: "report", id: "D-4/q.md" },
        question: { issue: "D-4", report: "q.md", agent: "w1", options: ["Tonight", "Tomorrow"] },
      },
      {
        kind: "blocked",
        audience: "operator",
        title: '400 {"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API. Go to Plans."}}',
        short_title: '400 {"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API. Go to Plans."}}',
        why: "'/tmp/wt/d5' is not inside a git repository",
        age: 60,
        project: "demo",
        command: "cadence x",
        subject: { kind: "issue", id: "D-5" },
      },
    ];
    const v = await renderRail(needs);
    await settle(() => assert(v.host.querySelectorAll('[data-need="staged_write"]').length === 1, "staged approval rendered"));
    const initialBadge = v.badge();
    assert(initialBadge === 3, `expected total badge count 3, got ${initialBadge}`);

    assert(v.host.querySelector('[data-triage-filter="all"]'), "All triage chip renders");
    assert(v.host.querySelector('[data-triage-filter="approvals"]'), "Approvals triage chip renders");
    assert(v.host.querySelector('[data-triage-filter="reviews"]'), "Reviews triage chip renders");
    assert(v.host.querySelector('[data-triage-filter="blocked"]'), "Blocked triage chip renders");

    // Readable title + preserved raw detail on blocked TodoCard
    const blockedTitle = v.host.querySelector('[data-need="blocked"] .todo-title')?.textContent ?? "";
    const blockedSummary = v.host.querySelector('[data-need="blocked"] .rc-summary')?.textContent ?? "";
    assert(blockedTitle === "Provider credit balance too low", `unexpected blocked title: ${blockedTitle}`);
    assert(blockedSummary === "Worktree is not inside a git repository", `expected normalized why summary, got: ${blockedSummary}`);

    // Filter to Blocked -> only blocked card visible, badge unchanged
    await click(v.host.querySelector('[data-triage-filter="blocked"]'));
    assert(!v.host.querySelector('[aria-label="Pending approval"]'), "Blocked filter hides Pending approval");
    assert(!v.host.querySelector('[data-need="question"]'), "Blocked filter hides Reviews item");
    assert(v.host.querySelector('[data-need="blocked"]'), "Blocked filter keeps Blocked item");
    assert(v.badge() === initialBadge, "filtering must not mutate unfiltered useHomeCount");

    // Remove the blocked item while Blocked filter is active -> falls back cleanly to All instead of blank panel
    await v.update([needs[0]!]);
    await settle(() => {
      assert(v.host.querySelector('[data-triage-filter="all"]')?.getAttribute("aria-pressed") === "true", "empty filtered category falls back to All");
      assert(v.host.querySelector('[data-need="question"]'), "fallback reveals remaining Reviews item");
      assert(v.host.querySelector('[data-need="staged_write"]'), "fallback reveals remaining Approval item");
    });

    // TurnBar Review focus signal selects Approvals on desktop without opening mobile drawer
    await v.update(needs, false, 1);
    await settle(() => {
      assert(v.host.querySelector('[data-triage-filter="approvals"]')?.getAttribute("aria-pressed") === "true", "highlightApprovals selects Approvals filter");
      assert(!v.host.querySelector('[data-need="question"]'), "Approvals filter focuses away from non-approval items");
      assert(v.host.querySelector('.activity-pin.is-highlighted'), "highlightApprovals pulses Pending approval container");
    });

    // Narrow viewport: TurnBar Review focus also opens the Activity drawer
    Object.defineProperty(win, "innerWidth", { value: 390, configurable: true, writable: true });
    await v.update(needs, false, 2);
    await settle(() => {
      const needsDrawer = document.querySelector('[data-drawer="needs"]');
      assert(needsDrawer, "narrow viewport highlightApprovals opens Activity drawer");
      assert(needsDrawer.querySelector('[data-triage-filter="approvals"]')?.getAttribute("aria-pressed") === "true", "mobile drawer focuses Approvals");
    });
    Object.defineProperty(win, "innerWidth", { value: 1280, configurable: true, writable: true });

    await v.done();
  }

  // ---- 2. App-grouped Pending approval + Review group queue + inline preview accordion & consent guard ----
  {
    stagedRows = [
      makeConnectedSend(gmailSendId, "Email onboarding checklist", "gmail", "Gmail"),
      makeConnectedSend(gmailSend2Id, "Email follow-up summary", "gmail", "Gmail"),
      makeConsentRow(shareReqId),
    ];
    const v = await renderRail([]);
    await settle(() => assert(v.host.querySelectorAll('[data-approval-group]').length === 2, "two app groups render (Gmail and Workspace)"));

    const gmailGroup = v.host.querySelector('[data-approval-group="Gmail"]');
    const wsGroup = v.host.querySelector('[data-approval-group="Workspace"]');
    assert(gmailGroup && wsGroup, "Gmail (2) and Workspace (1) groups render");
    assert(
      gmailGroup.querySelector('[data-review-group="Gmail"]')?.textContent?.trim() === "Review group (2)",
      "multi-item group renders Review group (2)",
    );
    assert(
      !wsGroup.querySelector('[data-review-group]'),
      "singleton Workspace (1) group must omit Review group (1)",
    );

    // Collapsed DOM contracts on staged_write must hold strictly
    for (const card of Array.from(v.host.querySelectorAll('[data-need="staged_write"]'))) {
      assert(!card.hasAttribute("data-open"), "collapsed card has no data-open");
      assert(!card.querySelector("dl, pre"), "collapsed card contains no dl or pre");
      assert(!labelled(card, "Review"), "collapsed card contains no Review button");
    }

    // Clicking Review group (2) opens StagedWriteDetail scoped strictly to Gmail's 2 items ("1 of 2", not "1 of 3")
    await click(v.host.querySelector('[data-review-group="Gmail"]'));
    const detailEl = () => document.querySelector('[data-drawer="staged"]') as HTMLElement | null;
    await settle(() => assert(detailEl()?.textContent?.includes("Email onboarding checklist"), "Gmail group review opens Gmail item"));
    assert((detailEl()!.textContent ?? "").includes("1 of 2"), `Review group queue should be scoped to 2 Gmail items, got: ${detailEl()!.textContent}`);
    await click(detailEl()!.querySelector('button.s-drawer-close'));
    await settle(() => assert(!detailEl(), "decision drawer closed"));

    // Expand inline Quick preview on Gmail item -> inspect preview fields, JSON toggle, inline Send, and Full review
    await click(v.host.querySelector(`[data-staged-preview-toggle="${gmailSendId}"]`));
    const gmailPreview = v.host.querySelector(`[data-staged-preview="${gmailSendId}"]`);
    assert(gmailPreview, "inline preview body expands");
    assert((gmailPreview.textContent ?? "").includes("alex@example.com"), "preview displays connected account");
    assert((gmailPreview.textContent ?? "").includes("ops@example.com"), "preview displays recipient field");

    await click(v.host.querySelector(`[data-staged-json-toggle="${gmailSendId}"]`));
    assert(gmailPreview.querySelector("pre.staged-acc-json")?.textContent?.includes("ops@example.com"), "JSON toggle renders formatted raw payload");

    const sendBtn = v.host.querySelector(`[data-staged-quick-approve="${gmailSendId}"]`);
    const denyBtn = v.host.querySelector(`[data-staged-quick-deny="${gmailSendId}"]`);
    assert(sendBtn?.textContent?.trim() === "Send", `expected Send verb button, got ${sendBtn?.textContent}`);
    assert(denyBtn?.textContent?.trim() === "Deny", "Deny button rendered on simple action");

    // Failed inline decision surfaces an error alert without losing the accordion
    postHandler = (path) => path.includes(gmailSendId) ? { status: 403, body: { error: { code: "forbidden" } } } : null;
    await click(sendBtn);
    await settle(() => assert(gmailPreview.querySelector(".staged-acc-err[role='alert']"), "403 surfaces inline alert in accordion"));

    // Successful inline approve posts to /api/assist/actions/:id/approve
    postHandler = null;
    await click(v.host.querySelector(`[data-staged-quick-approve="${gmailSendId}"]`));
    await settle(() => assert(posts.some((p) => p.path === `/api/assist/actions/${gmailSendId}/approve`), "inline Send posts approve"));

    // Expand consent row -> MUST hide inline approve/deny and expose Full review
    await click(v.host.querySelector(`[data-staged-preview-toggle="${shareReqId}"]`));
    const consentPreview = v.host.querySelector(`[data-staged-preview="${shareReqId}"]`);
    assert(consentPreview, "consent item expands preview");
    assert(!consentPreview.querySelector("[data-staged-quick-approve]"), "consent item must not expose inline approve");
    assert(!consentPreview.querySelector("[data-staged-quick-deny]"), "consent item must not expose inline deny");
    await click(consentPreview.querySelector(`[data-staged-full-review="${shareReqId}"]`));
    await settle(() => assert(detailEl()?.textContent?.includes("Publish billing configuration"), "Full review button opens StagedWriteDetail"));
    await click(detailEl()!.querySelector('button.s-drawer-close'));
    await settle(() => assert(!detailEl(), "consent detail drawer closed"));

    // Read-only mode hides inline approve/deny even on simple connected send
    await v.update([], true);
    await click(v.host.querySelector(`[data-staged-preview-toggle="${gmailSend2Id}"]`));
    const roPreview = v.host.querySelector(`[data-staged-preview="${gmailSend2Id}"]`);
    assert(roPreview && !roPreview.querySelector("[data-staged-quick-approve]") && !roPreview.querySelector("[data-staged-quick-deny]"), "read-only hides inline decide buttons");

    await v.done();
  }

  // ---- 3. Fail-tone agent feed item normalizes git worktree path errors ----
  {
    stagedRows = [];
    agentsReply = {
      daemon: "ok",
      totals: null,
      agents: [],
      feed_items: [
        {
          id: "run-1",
          alias: "worker-1",
          look: "worker",
          role: "Worker",
          state: "failed",
          state_label: "Blocked",
          action_verb: "FAIL",
          latest_action: "'/home/ubuntu/wt/cad-1' is not inside a git repository",
          task_title: "Fix build",
          ticket_id: "CAD-99",
          updated_at: new Date(now - AGO).toISOString(),
          started_at: null,
          runner_label: "local",
          steps: [],
          category: "working",
        },
      ],
      by_issue: {},
    };
    await React.act(async () => {
      await resources.agents.revalidate();
    });
    const v = await renderRail([]);
    await settle(() => assert(v.host.querySelector('[data-feed-item="run-1"]'), "agent feed item rendered"));
    const feedCard = v.host.querySelector('[data-feed-item="run-1"]')!;
    assert(
      feedCard.querySelector(".rc-title")?.textContent?.trim() === "Worktree is not inside a git repository",
      `expected normalized git worktree title, got ${feedCard.querySelector(".rc-title")?.textContent}`,
    );
    assert(
      feedCard.querySelector(".rc-summary")?.textContent?.includes("/home/ubuntu/wt/cad-1"),
      "raw git path preserved in summary",
    );
    await v.done();
  }

  // ---- 4. CAD-3166: Count parity, Needs attention dedupe + 5-row cap + Show more, and clean runner labels ----
  {
    stagedRows = [
      makeConnectedSend(gmailSendId, "Email onboarding checklist", "gmail", "Gmail"),
    ];
    agentsReply = {
      daemon: "ok",
      totals: null,
      agents: [],
      feed_items: [
        // Duplicate of local_assignment_todos DEMOCOMPANY-3 -> must be deduped from Needs attention and badge
        {
          id: "feed-dup-demo3",
          alias: "Local · local · session-ap_11223344",
          look: "worker",
          role: "Worker",
          state: "failed",
          state_label: "Blocked",
          action_verb: "FAIL",
          latest_action: "Duplicate copy of DEMOCOMPANY-3",
          task_title: "Storyboard dup",
          ticket_id: "DEMOCOMPANY-3",
          updated_at: new Date(now - AGO).toISOString(),
          started_at: null,
          runner_label: "local",
          steps: [],
          category: "working",
        },
        ...Array.from({ length: 6 }, (_, i) => ({
          id: `feed-att-${i + 1}`,
          alias: i === 0 ? "Local · local · session-ap_99887766" : `worker-${i + 1}`,
          look: "worker",
          role: "Worker",
          state: "blocked",
          state_label: "Blocked",
          action_verb: "FAIL",
          latest_action: `Blocked item ${i + 1}`,
          task_title: `Blocked task ${i + 1}`,
          ticket_id: `CAD-20${i + 1}`,
          updated_at: new Date(now - AGO * (i + 2)).toISOString(),
          started_at: null,
          runner_label: "local",
          steps: [],
          category: "working",
        })),
      ],
      by_issue: {},
    };
    await React.act(async () => {
      await resources.agents.revalidate();
    });
    const ovExtra = {
      local_assignment_todos: [
        {
          issue_id: "DEMOCOMPANY-3",
          issue_title: "Review storyboard deliverables",
          category: "reviews",
          runner_label: "Local · local · session-ap_deadbeef",
          assignment: {
            assignment_id: "hla_demo_3",
            issue_id: "DEMOCOMPANY-3",
            state: "completed",
            generation: 1,
            client_agent_id: "session-ap_deadbeef",
          },
        },
      ],
    };
    const v = await renderRail([], false, 0, ovExtra);
    // 1 staged approval + 1 local_assignment + 6 unique uncovered feed attention = 8 total
    await settle(() => {
      assert(v.host.querySelector('[data-triage-filter="all"]')?.textContent?.trim() === "All 8", "All chip equals 8");
    });
    assert(v.badge() === 8, `sidebar badge (${v.badge()}) must equal Activity All (8)`);
    assert(
      v.host.querySelector(".needbtn .chip")?.textContent?.trim() === "8",
      `mobile Activity button count (${v.host.querySelector(".needbtn .chip")?.textContent}) must equal 8`,
    );

    const attentionSection = v.host.querySelector('[aria-label="Needs attention"]')!;
    assert(attentionSection.querySelector("h3 .todo-count")?.textContent?.trim() === "7", "Needs attention heading shows total count 7");
    assert(
      attentionSection.querySelectorAll("ul.todo-list > li").length === 5,
      "Needs attention caps initial display at 5 rows",
    );
    assert(
      !attentionSection.querySelector('[data-feed-item="feed-dup-demo3"]'),
      "duplicate feed item for DEMOCOMPANY-3 is deduped",
    );
    const localCardText = attentionSection.querySelector('[data-local-assignment-issue="DEMOCOMPANY-3"]')?.textContent ?? "";
    assert(
      localCardText.includes("Local runner") && !localCardText.includes("session-ap_"),
      `local assignment subtitle should be cleaned, got: ${localCardText}`,
    );
    const noisyFeedCardText = attentionSection.querySelector('[data-feed-item="feed-att-1"]')?.textContent ?? "";
    assert(
      noisyFeedCardText.includes("Local") && !noisyFeedCardText.includes("session-ap_") && !noisyFeedCardText.includes("Local · local"),
      `feed card subtitle should strip session ID & duplicate Local, got: ${noisyFeedCardText}`,
    );

    const expandBtn = attentionSection.querySelector<HTMLButtonElement>("[data-attention-expand]");
    assert(expandBtn?.textContent?.trim() === "Show 2 more", `expected Show 2 more, got ${expandBtn?.textContent}`);
    await click(expandBtn);
    assert(
      attentionSection.querySelectorAll("ul.todo-list > li").length === 7,
      "clicking Show 2 more expands all 7 Needs attention rows",
    );
    assert(expandBtn?.textContent?.trim() === "Show fewer", "expanded button flips to Show fewer");
    await click(expandBtn);
    assert(attentionSection.querySelectorAll("ul.todo-list > li").length === 5, "Show fewer collapses back to 5 rows");

    await v.done();
  }

  console.log("home activity triage tests passed");
}

void main();
