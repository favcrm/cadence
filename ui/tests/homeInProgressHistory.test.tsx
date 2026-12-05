export {};
/**
 * CAD-3054: Home right-panel In progress section + inline tracking/steer
 * and `/activity` Job History page coverage.
 */
import type { AgentFeedItem, Overview } from "../src/lib/types";
import type { ResourceState } from "../src/lib/cache";
import type * as ManagedDeliveryModule from "../src/features/home/useManagedDeliveryActivity";
import type { HistoryStateFilter } from "../src/features/home/JobHistory";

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
  for (const name of ["addEventListener", "removeEventListener", "matchMedia"]) {
    if (typeof win[name] === "function") {
      Object.defineProperty(globalThis, name, {
        value: win[name].bind(win),
        configurable: true,
      });
    }
  }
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
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
  const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
  const NeedsRail = (require("../src/features/home/NeedsRail") as typeof import("../src/features/home/NeedsRail")).default;
  const JobHistory = (require("../src/features/home/JobHistory") as typeof import("../src/features/home/JobHistory")).default;
  const { useManagedDeliveryActivity } = require("../src/features/home/useManagedDeliveryActivity") as typeof ManagedDeliveryModule;
  const { jobLifecycleState, sortLiveFeedItems } = require("../src/features/home/feedRailModel") as typeof import("../src/features/home/feedRailModel");

  const items: AgentFeedItem[] = [
    {
      id: "job-working",
      alias: "agy-dev-1",
      role: "Developer",
      state: "working",
      state_label: "Working",
      ticket_id: "CAD-2740",
      task_title: "Implementing feature",
      action_verb: "WORKING",
      latest_action: "Running cargo test -p cadence-cli",
      updated_at: "2026-12-05T07:20:00Z",
      started_at: "2026-12-05T07:19:00Z",
      steps: [
        { label: "Claimed lane", status: "done" },
        { label: "Running tests", status: "active" },
        { label: "Report SHA", status: "wait" },
      ],
      category: "working",
    },
    {
      id: "job-direct",
      alias: "ops-assistant",
      role: "Assistant",
      state: "working",
      state_label: "Working",
      ticket_id: null,
      task_title: "Draft vendor comparison",
      action_verb: "WORKING",
      latest_action: "Aggregating cost lines",
      updated_at: "2026-12-05T07:19:30Z",
      started_at: "2026-12-05T07:19:00Z",
      steps: [
        { label: "Started", status: "done" },
        { label: "Aggregating", status: "active" },
      ],
      category: "working",
    },
    {
      id: "job-stalled",
      alias: "claude-dev-2",
      role: "Developer",
      state: "unverifiable",
      state_label: "Unverifiable",
      ticket_id: "CAD-2689",
      task_title: "Auth guard patch",
      action_verb: "STALE",
      latest_action: "No recent daemon heartbeat reported past threshold.",
      updated_at: "2026-12-05T07:14:00Z",
      started_at: null,
      steps: [
        { label: "Lane opened", status: "done" },
        { label: "Heartbeat silent", status: "wait" },
      ],
      category: "working",
    },
    {
      id: "job-done",
      alias: "cad2713-dev",
      role: "Developer",
      state: "completed",
      state_label: "Completed",
      ticket_id: "CAD-2713",
      task_title: "Open PR #2418",
      action_verb: "REPORTED",
      latest_action: "Opened PR #2418",
      updated_at: "2026-12-05T06:50:00Z",
      started_at: null,
      steps: [{ label: "Done", status: "done" }],
      category: "completed",
    },
  ];

  assert(jobLifecycleState(items[0]) === "in_progress", "working maps to in_progress");
  assert(jobLifecycleState(items[2]) === "stalled", "unverifiable maps to stalled");
  assert(jobLifecycleState(items[3]) === "finished", "completed maps to finished");
  const sortedLive = sortLiveFeedItems(items.slice(0, 3));
  assert(sortedLive[0].id === "job-stalled", "stalled job floats to top of In progress");

  const originalFetch = globalThis.fetch;
  try {
    globalThis.fetch = (async (input: unknown) => {
      const pathname = new URL(String(input), "http://localhost").pathname;
      if (pathname === "/api/agents") {
        return new Response(
          JSON.stringify({ daemon: "ok", totals: null, agents: [], feed_items: items }),
          { headers: { "Content-Type": "application/json" } },
        );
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
        github: { state: "ok" },
        daemon: { reachable: true },
        generated_at: Date.now(),
      },
      error: null,
      asOf: Date.now(),
      inFlight: false,
    };

    const steered: Array<{ id: string; note: string }> = [];
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    function RailProbe() {
      const managedDelivery = useManagedDeliveryActivity(undefined, false, () => {});
      return React.createElement(NeedsRail, {
        overview,
        managedDelivery,
        readOnly: false,
        streamHealthy: true,
        onSteerFeedItem: (item: AgentFeedItem, note: string) => steered.push({ id: item.id, note }),
      });
    }

    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(NavigationProvider, {
            adapter: hostNavigation,
            children: React.createElement(RailProbe),
          }),
        ),
      );
    });
    await flush();

    const inProgSection = host.querySelector('[aria-label="In progress"]');
    assert(inProgSection, "In progress section renders for live jobs");
    const liveCards = Array.from(inProgSection.querySelectorAll('li[data-feed-item]'));
    assert(liveCards.length === 3, `expected 3 live cards, got ${liveCards.length}`);
    assert(liveCards[0].getAttribute("data-feed-item") === "job-stalled", "stalled job renders first in In progress");
    assert(inProgSection.querySelector('a[href="/activity?state=in_progress"]'), "In progress heading links to /activity?state=in_progress");
    assert(inProgSection.querySelector('a[href="/activity?state=stalled"]'), "stalled chip links to /activity?state=stalled");
    assert(host.querySelector('a[href="/activity"]'), "View all links to /activity");

    const workingCard = liveCards.find((li) => li.getAttribute("data-feed-item") === "job-working");
    assert(workingCard, "working card present");
    const peekBtn = workingCard.querySelector<HTMLButtonElement>(".rc-peek-btn");
    assert(peekBtn, "inline expand button present");
    await React.act(async () => {
      peekBtn.click();
    });
    await flush();
    assert(!document.querySelector('[data-drawer="feed-detail"]'), "clicking inline expand does not open drawer");
    const steerInput = workingCard.querySelector<HTMLInputElement>(".rc-steer-input");
    const steerForm = workingCard.querySelector<HTMLFormElement>(".rc-steer-form");
    assert(steerInput && steerForm && steerForm.noValidate, "steer form renders with noValidate");
    await React.act(async () => {
      const setter = Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")?.set;
      setter?.call(steerInput, "keep patch minimal");
      steerInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await React.act(async () => {
      steerForm.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    assert(steered.length === 1 && steered[0].id === "job-working" && steered[0].note === "keep patch minimal", "inline steer invokes onSteerFeedItem");

    // Mount /activity JobHistory page and verify filters + row drawer
    function HistoryProbe() {
      const [filter, setFilter] = React.useState<HistoryStateFilter>("all");
      return React.createElement(JobHistory, {
        stateFilter: filter,
        onStateFilter: setFilter,
        readOnly: false,
        homeHref: "/",
      });
    }
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(NavigationProvider, {
            adapter: hostNavigation,
            children: React.createElement(HistoryProbe),
          }),
        ),
      );
    });
    await flush();
    assert(host.querySelectorAll("[data-history-row]").length === 4, "JobHistory renders all 4 dispatched jobs");
    const directScope = host.querySelector<HTMLButtonElement>('[data-history-scope="direct"]');
    assert(directScope, "Direct jobs scope button renders");
    await React.act(async () => {
      directScope.click();
    });
    await flush();
    assert(host.querySelectorAll("[data-history-row]").length === 1, "Direct jobs scope filters to job-direct");

    const allScope = host.querySelector<HTMLButtonElement>('[data-history-scope="all"]');
    await React.act(async () => {
      allScope?.click();
    });
    const stalledFilter = host.querySelector<HTMLButtonElement>('[data-history-filter="stalled"]');
    await React.act(async () => {
      stalledFilter?.click();
    });
    await flush();
    const filteredRows = host.querySelectorAll("[data-history-row]");
    assert(filteredRows.length === 1 && filteredRows[0].getAttribute("data-history-row") === "job-stalled", "Stalled pill filters to stalled job");
    await React.act(async () => {
      (filteredRows[0] as HTMLButtonElement).click();
    });
    await flush();
    assert(document.querySelector('[data-drawer="feed-detail"]'), "clicking history row opens RailFeedDrawer");

    await React.act(async () => {
      root.unmount();
    });
    host.remove();
    console.log("homeInProgressHistory checks passed");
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
