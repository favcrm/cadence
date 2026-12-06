export {};
/**
 * CAD-2786: Home right-panel Feed revamp tests:
 *  - parses shared AOS-759 fixture & orders attention_required -> working -> monitoring -> completed
 *  - maps running + silent_secs >= 240 to `unverifiable` in fallback projection
 *  - mounts the Home activity rail and verifies direct Feed access,
 *    drawer command and clipboard feedback, Ask handoff, and a live-only status indicator.
 */
import type { Agent, AgentFeedItem, Overview } from "../src/lib/types";
import type { ResourceState } from "../src/lib/cache";
import type * as ManagedDeliveryModule from "../src/features/home/useManagedDeliveryActivity";
import type * as TodoLocalModule from "../src/features/home/todoLocal";

declare function require(name: string): any;

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

async function flush() {
  for (let i = 0; i < 4; i++) {
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 0));
  }
}

async function main() {
  const fs = require("fs");
  const path = require("path");
  const processMod = require("process");
  const fixturePath = path.join(processMod.cwd(), "tests/fixtures/aos759-agent-feed.fixture.json");
  const feedItems = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as AgentFeedItem[];
  assert(
    Array.isArray(feedItems) && feedItems.length >= 4,
    "aos759 fixture contains AgentFeedItem[] array",
  );

  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement",
    "HTMLButtonElement", "SVGElement", "navigator", "MutationObserver",
    "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent", "location",
    "history", "sessionStorage",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
    });
  }
  let copiedText = "";
  Object.defineProperty(win.navigator, "clipboard", {
    value: { writeText: async (text: string) => { copiedText = text; } },
    configurable: true,
  });
  Object.defineProperty(globalThis, "crypto", {
    value: require("crypto").webcrypto,
    configurable: true,
  });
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
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const NeedsRail = (require("../src/features/home/NeedsRail") as typeof import("../src/features/home/NeedsRail")).default;
  const { useManagedDeliveryActivity } = require("../src/features/home/useManagedDeliveryActivity") as typeof ManagedDeliveryModule;
  const { useHomeCount } = require("../src/features/home/todoLocal") as typeof TodoLocalModule;
  const {
    buildFallbackFeedItems,
    feedCategoriesForItem,
    mergeFeedItems,
  } = require("../src/features/home/feedRailModel") as typeof import("../src/features/home/feedRailModel");

  const originalFetch = globalThis.fetch;
  try {
    // 1. Model invariants: sorting, action classification, stale heartbeat decay
    const shuffled = [...feedItems].reverse();
    const sorted = mergeFeedItems(shuffled, []);
    assert(
      sorted[0].state === "action_required",
      `attention items sort first (got ${sorted[0].state})`,
    );
    assert(
      feedCategoriesForItem(sorted[0]).includes("action"),
      "action_required card carries `action` filter category",
    );

    const staleAgent: Agent = {
      alias: "stale-worker",
      provider: "codex",
      endpoint_kind: "cli",
      role: "worker",
      team_role: null,
      model: null,
      model_reported: null,
      model_configured: null,
      model_source: null,
      effort: null,
      effort_reported: null,
      effort_source: null,
      effort_applicable: false,
      quota: null,
      usage_limit: null,
      state: "running",
      group: "cadence",
      group_root: false,
      running: 1,
      queued: 0,
      unknown: 0,
      parked: 0,
      fenced: false,
      on: ["CAD-2786"],
      tasks: [],
      message: null,
      dead: false,
      silent_secs: 260,
      last_activity: new Date(Date.now() - 260_000).toISOString(),
    };
    const fallback = buildFallbackFeedItems({
      agents: [staleAgent],
      reportsByAlias: new Map(),
    });
    assert(fallback.length === 1 && fallback[0].state === "unverifiable", "running + silent >= 240s decays to unverifiable");

    // 2. Mounted Home activity interaction
    let compatibleGate = false;
    globalThis.fetch = (async (input: unknown) => {
      const pathname = new URL(String(input), "http://localhost").pathname;
      if (pathname === "/api/agents") {
        return new Response(
          JSON.stringify({
            daemon: "ok",
            totals: null,
            agents: [],
            feed_items: feedItems,
          }),
          { headers: { "Content-Type": "application/json" } },
        );
      }
      if (pathname === "/api/approvals/gate") {
        return Response.json({
          ok: true,
          project: "cadence", issue: "CAD-2777", repo: "favcrm/cadence", pr: 2157,
          state: "ready",
          details: { head_sha: feedItems[0]!.head_sha, reasons: [] },
          managed_review: { phase: compatibleGate ? "not_started" : "ready_to_queue", slots: [] },
          // An incompatible response omits the drawer's checklist.
          ...(compatibleGate ? { checklist: [] } : {}),
        });
      }
      return new Response(JSON.stringify({}), { headers: { "Content-Type": "application/json" } });
    }) as typeof fetch;

    resetPrivateSession();
    allowPrivateReads();
    await React.act(async () => {
      await resources.agents.revalidate();
    });

    const overview: ResourceState<Overview> = {
      status: "ok",
      data: {
        needs_me: [],
        drift: { matched: true },
        projects: [],
        managed_delivery_targets: [{
          project: "cadence", issue: "CAD-2777", repo: "favcrm/cadence", pr: 2157,
          title: "Hosted issue controls",
        }],
        github: { state: "ok" },
        daemon: { reachable: true },
        generated_at: Date.now(),
      },
      error: null,
      asOf: Date.now(),
      inFlight: false,
    };

    const asked: AgentFeedItem[] = [];
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    function Probe({ data, streamHealthy }: { data: ResourceState<Overview>; streamHealthy: boolean }) {
      const managedDelivery = useManagedDeliveryActivity(data.data?.managed_delivery_targets, true, () => {});
      const homeCount = useHomeCount(data.data?.needs_me, 0, data.data, managedDelivery);
      return React.createElement(React.Fragment, null,
        React.createElement("output", { "aria-label": "Home count" }, homeCount),
        React.createElement(NeedsRail, {
          overview: data,
          managedDelivery,
          readOnly: false,
          streamHealthy,
          onAskFeedItem: (item: AgentFeedItem) => asked.push(item),
        }),
      );
    }
    async function renderProbe(data: ResourceState<Overview>, streamHealthy = false) {
      await React.act(async () => {
        root.render(React.createElement(LocaleProvider, null, React.createElement(Probe, { data, streamHealthy })));
      });
      await flush();
    }
    await renderProbe(overview, true);

    assert(!Array.from(host.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Feed"), "no Feed tab is needed to access activity");

    const livePill = host.querySelector(".rail-stream-pill");
    assert(livePill?.textContent?.trim() === "Live", `shows Live indicator (got ${livePill?.textContent})`);

    const cards = Array.from(host.querySelectorAll(".needsrail li[data-feed-item][data-feed-state]"));
    assert(cards.length === feedItems.length, `renders all ${feedItems.length} feed cards directly`);
    const operatorItem = feedItems.find((item) => item.operator_action?.command.includes("delivery enqueue"));
    assert(operatorItem, "fixture includes an operator command");
    const operatorCard = cards.find((card) => card.getAttribute("data-feed-state") === operatorItem.state);
    assert(operatorCard, "an unverified managed candidate does not replace the operator action");
    const title = operatorCard.querySelector<HTMLButtonElement>(".rc-title");
    assert(title, "operator activity has a title button");
    await React.act(async () => {
      title.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    await flush();
    const drawer = document.querySelector('[data-drawer="feed-detail"]');
    assert(drawer, "activity opens the existing feed detail drawer");
    assert(drawer.textContent?.includes("Operator-only terminal command"), "drawer displays the operator-only notice");
    assert(drawer.querySelector(".cmd-pre")?.textContent?.includes("delivery enqueue"), "drawer displays the operator command");

    // Copy CLI writes to clipboard cleanly and fails closed on clipboard error.
    const copyBtn = Array.from(drawer.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Copy CLI"),
    );
    assert(copyBtn, "Copy CLI button present in drawer");
    await React.act(async () => {
      copyBtn.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    await flush();
    assert(copiedText.includes("delivery enqueue"), "Copy CLI wrote exact command to clipboard");
    assert(Boolean(copyBtn.textContent?.includes("Copied")), "Copy CLI button reflects Copied state");

    Object.defineProperty(win.navigator, "clipboard", {
      value: { writeText: async () => { throw new Error("clipboard denied"); } },
      configurable: true,
    });
    await React.act(async () => {
      copyBtn.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    await flush();
    assert(copyBtn.textContent?.trim() === "Copy failed", `Copy CLI fails closed on error (got ${copyBtn.textContent})`);
    assert(!copyBtn.textContent?.includes("Copied"), "Failed clipboard write must never claim Copied");

    const askBtn = Array.from(drawer.querySelectorAll("button")).find((b) =>
      b.textContent?.trim().startsWith("Ask "),
    );
    assert(askBtn, "Ask button present in drawer");
    await React.act(async () => {
      askBtn.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    assert(asked.length === 1 && asked[0].id === operatorItem.id, "drawer Ask callback receives the selected Feed item");
    await renderProbe(overview);
    assert(!host.querySelector(".rail-stream-pill") && !host.textContent?.includes("Poll 15s"), "background polling displays neither a poll badge nor a false Live indicator");
    await renderProbe(overview, true);
    assert(host.querySelector(".rail-stream-pill")?.textContent?.trim() === "Live", "recovering the stream restores Live");

    const retired = { ...overview, data: { ...overview.data!, managed_delivery_targets: [] } };
    await renderProbe(retired);
    compatibleGate = true;
    Object.defineProperty(win, "innerWidth", { value: 1440, configurable: true });
    await renderProbe(overview);
    const openDelivery = [...host.querySelectorAll<HTMLButtonElement>(".rc-title")]
      .find((button) => button.textContent === "Hosted issue controls");
    assert(openDelivery && !openDelivery.disabled, "a verified managed action is usable");
    assert(host.querySelector(".needbtn .chip")?.textContent?.trim() === "1", "the rail launcher counts the managed-only action");
    assert(host.querySelector('[aria-label="Home count"]')?.textContent === "1", "the Home badge counts the same action");
    await React.act(async () => { openDelivery.focus(); openDelivery.click(); });
    assert(document.querySelector('[data-drawer="delivery-activity"]'), "the action opens its delivery drawer");
    const heading = host.querySelector<HTMLElement>("[data-home-activity-focus]");
    assert(heading, "Activity heading exists");
    const focused = require("node:events").once(heading, "focus", { signal: AbortSignal.timeout(500) });
    await renderProbe(retired);
    await focused;
    assert(document.activeElement === heading, "retiring the selected card returns keyboard focus to Activity");
    assert(!document.querySelector('[data-drawer="delivery-activity"]'), "retiring the selected card closes its drawer");
    assert(host.querySelector('[aria-label="Home count"]')?.textContent === "0", "retirement removes the managed action from the badge");
    await renderProbe(overview);
    assert(!document.querySelector('[data-drawer="delivery-activity"]'), "a returning candidate does not reopen the retired selection");

    // Drive the three clocks without sleeping: slow feedback, request deadline,
    // then the normal poll for candidates beyond the two startup batches.
    const jobs = new Map<number, () => void>();
    const setWindowTimeout = win.setTimeout.bind(win);
    win.setTimeout = (fn: () => void, delay: number, ...args: []) => {
      if (delay !== 400 && delay !== 12_000) return setWindowTimeout(fn, delay, ...args);
      jobs.set(delay, fn);
      return -delay;
    };
    const clearWindowTimeout = win.clearTimeout.bind(win);
    win.clearTimeout = (id: number) => {
      if (id < 0) jobs.delete(-id);
      else clearWindowTimeout(id);
    };
    const setWindowInterval = win.setInterval.bind(win);
    win.setInterval = (fn: () => void, delay: number, ...args: []) => {
      if (delay !== 45_000) return setWindowInterval(fn, delay, ...args);
      jobs.set(delay, fn);
      return -delay;
    };
    const clearWindowInterval = win.clearInterval.bind(win);
    win.clearInterval = (id: number) => {
      if (id < 0) jobs.delete(-id);
      else clearWindowInterval(id);
    };
    const fetchAgents = globalThis.fetch;
    const requests: number[] = [];
    const replies = new Map<number, { resolve: (response: Response) => void; signal: AbortSignal }>();
    const candidates = Array.from({ length: 7 }, (_, i) => ({
      project: "cadence", repo: "favcrm/cadence", issue: `CAD-${800 + i}`, pr: 100 + i, title: `Delivery fixture ${i + 1}`,
    }));
    const gateResponse = (pr: number, phase: string, moved = false) => {
      const { project, repo, issue } = candidates[pr - 100]!;
      return Response.json({
        ok: true, project, repo, issue, pr, state: "ready", checklist: [],
        details: { head_sha: "a".repeat(40), live_head_sha: (moved ? "b" : "a").repeat(40), reasons: [] },
        managed_review: { phase, slots: [] },
      });
    };
    globalThis.fetch = (input, init) => {
      const url = new URL(String(input), "http://localhost");
      if (url.pathname !== "/api/approvals/gate") return fetchAgents(input, init);
      const pr = Number(url.searchParams.get("pr"));
      requests.push(pr);
      if (pr >= 103 && pr <= 105) return Promise.resolve(gateResponse(pr, "reviewing"));
      return new Promise((resolve, reject) => {
        const signal = init?.signal;
        assert(signal, "gate read is cancelable");
        signal.addEventListener("abort", () => reject(signal.reason), { once: true });
        replies.set(pr, { resolve, signal });
      });
    };
    const deliveryStatus = () => host.querySelector('[aria-label="Delivery status"]');
    const checkTimer = async (delay: number) => {
      const fn = jobs.get(delay);
      assert(fn, `missing delivery timer at ${delay}ms`);
      await React.act(async () => fn());
    };
    const reply = async (pr: number, phase: string, moved = false) => {
      const response = replies.get(pr);
      assert(response, `PR #${pr} must have a request in flight`);
      await React.act(async () => response.resolve(gateResponse(pr, phase, moved)));
    };
    await renderProbe({ ...overview, data: { ...overview.data!, managed_delivery_targets: candidates } });
    assert(requests.join() === "100,101,102" && !deliveryStatus(), "only the first three requests start; fast feedback stays quiet");
    await reply(100, "ready_for_approval");
    assert(host.querySelector('[aria-label="Pending approval"]')?.textContent?.includes("Delivery fixture 1"),
      "a verified approval appears before the rest of its batch settles");
    await checkTimer(400);
    assert(deliveryStatus()?.textContent?.includes("Loading PR status for 2 pull requests…"), "only the two unresolved in-flight reads are shown");
    await reply(102, "ready_to_queue", true);
    assert(!host.textContent?.includes("Ready to queue") && deliveryStatus()?.textContent?.includes("Loading PR status…"),
      "a moved head is not actionable and does not block the remaining read");
    await checkTimer(12_000);
    assert(replies.get(101)?.signal.aborted && requests.join() === "100,101,102,103,104,105", "the deadline releases the next batch");
    assert(!deliveryStatus()?.querySelector('[role="status"]') && !requests.includes(106), "unchecked candidates do not look like active reads");
    assert(host.querySelector('[aria-label="Home count"]')?.textContent === "1", "unavailable gate reads never count as pending decisions");
    const retry = deliveryStatus()?.querySelector<HTMLButtonElement>('[aria-label="Retry delivery status for CAD-801"]');
    assert(retry, "the timed-out PR has its own Retry");
    await React.act(async () => { retry.focus(); retry.click(); });
    assert(retry.textContent?.trim() === "Retrying…" && requests.at(-1) === 101, "Retry prioritizes only the selected PR");
    await React.act(async () => retry.click());
    assert(requests.filter((pr) => pr === 101).length === 2, "repeated clicks do not duplicate a pending retry");
    await reply(101, "ready_for_approval");
    assert(!retry.isConnected && host.querySelector('[aria-label="Home count"]')?.textContent === "2", "successful retry clears the failure and adds the verified approval");
    await checkTimer(45_000);
    assert(requests.at(-1) === 106, "the background poll reaches the seventh PR");
    await renderProbe(retired);
    assert(replies.get(106)?.signal.aborted && !deliveryStatus(), "retiring the targets cancels the request without leaking a failure");

    await React.act(async () => {
      root.unmount();
    });
    host.remove();
    console.log("home feed rail checks passed");
  } finally {
    globalThis.fetch = originalFetch;
    resetPrivateSession();
    win.close();
    loader.prototype.require = originalRequire;
  }
}

void main().catch((err) => {
  console.error(err);
  require("process").exit(1);
});
