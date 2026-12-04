export {};
/**
 * CAD-2806: Home To do, Detail Drawer, and Notifications bell integration for
 * `hosted_local_assignments`.
 */
import type { HostedLocalAssignmentTodo, Overview } from "../src/lib/types";
import type { ResourceState } from "../src/lib/cache";
import type { NotificationInbox as Inbox } from "../src/features/threads/humanThreadsClient";

declare function require(name: string): any;
declare const process: { exit(code?: number): never };

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

async function flush() {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 0));
  }
}

async function main() {
  const fs = require("fs");
  const path = require("path");
  const processMod = require("process");
  const fixturePath = path.join(processMod.cwd(), "tests/fixtures/local-assignment-todos.fixture.json");
  const fixtureTodos = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as HostedLocalAssignmentTodo[];
  assert(
    Array.isArray(fixtureTodos) && fixtureTodos.length === 2,
    "shared fixture contains DEMOCOMPANY-45 and DEMOCOMPANY-44 local assignment todos",
  );
  const contract = JSON.parse(fs.readFileSync(path.join(path.dirname(fixturePath), "overview-assignment-todos.contract.json"), "utf8")) as {
    summaryRequest: string;
    todosRequest: string;
    summaryMarker: Pick<Overview, "local_assignment_todos_deferred">;
    emptyTodos: { local_assignment_todos: HostedLocalAssignmentTodo[] };
  };

  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  const pointerCtor = win.PointerEvent ?? win.MouseEvent;
  for (const name of [
    "window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement",
    "HTMLButtonElement", "HTMLDialogElement", "SVGElement", "navigator", "MutationObserver",
    "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent", "PointerEvent", "location",
    "history", "sessionStorage", "localStorage",
  ]) {
    const val = name === "window" ? win : name === "PointerEvent" ? pointerCtor : win[name];
    Object.defineProperty(globalThis, name, {
      value: val,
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
  Object.defineProperty(globalThis, "crypto", {
    value: require("crypto").webcrypto,
    configurable: true,
  });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });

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
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const {
    isLocalAssignmentReviewed,
    localAssignmentFingerprint,
    markLocalAssignmentReviewed,
    pendingLocalAssignmentCount,
    resetTodoLocal,
    useTodoLocal,
    useHomeCount,
  } = require("../src/features/home/todoLocal") as typeof import("../src/features/home/todoLocal");
  const { localAssignmentPresentation, sortUnifiedTodos } = require("../src/features/home/railModel") as typeof import("../src/features/home/railModel");
  const NeedsRail = (require("../src/features/home/NeedsRail") as typeof import("../src/features/home/NeedsRail")).default;
  const NotificationInbox = (require("../src/features/threads/NotificationInbox") as typeof import("../src/features/threads/NotificationInbox")).default;
  const { NotificationToastProvider } = require("../src/features/threads/NotificationToast") as typeof import("../src/features/threads/NotificationToast");

  const originalFetch = globalThis.fetch;
  try {
    resetTodoLocal();
    // 1. Model invariants: sorting & reviewed fingerprint generation bump
    const sorted = sortUnifiedTodos([
      { kind: "local_assignment", key: "hla:DEMOCOMPANY-44", category: "blocked", item: fixtureTodos[1]! },
      { kind: "local_assignment", key: "hla:DEMOCOMPANY-45", category: "reviews", item: fixtureTodos[0]! },
    ]);
    assert(sorted[0]?.kind === "local_assignment" && sorted[0].item.issue_id === "DEMOCOMPANY-45", "reviews sorts before blocked");
    assert(localAssignmentPresentation(fixtureTodos[1]!).tone === "fail", "blocked uses fail tone");
    assert(localAssignmentPresentation(fixtureTodos[0]!).cueLabel === "Review", "result uses Review cue");

    const g1 = fixtureTodos[0]!;
    const g2: HostedLocalAssignmentTodo = {
      ...g1,
      assignment: { ...g1.assignment, generation: 2 },
    };
    markLocalAssignmentReviewed(g1);
    assert(pendingLocalAssignmentCount([g1, fixtureTodos[1]!], useTodoLocalSnapshot()) === 1, "marked reviewed decrements count");
    assert(pendingLocalAssignmentCount([g2, fixtureTodos[1]!], useTodoLocalSnapshot()) === 2, "bumped generation re-surfaces ticket");
    resetTodoLocal();

    function useTodoLocalSnapshot() {
      let current: ReturnType<typeof useTodoLocal> | null = null;
      function Probe() {
        current = useTodoLocal();
        return null;
      }
      const el = document.createElement("div");
      const r = createRoot(el);
      React.act(() => { r.render(React.createElement(Probe)); });
      React.act(() => { r.unmount(); });
      return current!;
    }

    // 2. NeedsRail + RailTodoDrawer (Blocked Retry + Reviews Mark reviewed)
    allowPrivateReads();
    const overview: ResourceState<Overview> = {
      status: "ok",
      data: {
        needs_me: [],
        local_assignment_todos: fixtureTodos,
        drift: { matched: true },
        projects: [],
        github: { state: "unavailable" },
        daemon: { reachable: false },
        generated_at: 1,
      },
      error: null,
      asOf: Date.now(),
      inFlight: false,
    };

    const openedIssues: string[] = [];
    const toasts: string[] = [];
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(NeedsRail, {
            overview,
            readOnly: false,
            canLocalDispatch: true,
            scopedHost: true,
            hasLiveAgents: true,
            onOpenIssue: (id: string) => openedIssues.push(id),
            onToast: (msg: string) => toasts.push(msg),
          }),
        ),
      );
      await flush();
    });

    assert(host.textContent?.includes("DEMOCOMPANY-45 · Local worker finished Turn 1"), "rail renders result todo card");
    assert(host.textContent?.includes("DEMOCOMPANY-44 · Local kickoff blocked on allowlist"), "rail renders blocked todo card");
    // Open Blocked card drawer and confirm Retry & Cancel buttons render inside drawer (never on card)
    const cardButtons = host.querySelectorAll('.needrow button.rail-card-action');
    assert(cardButtons.length === 0, "no inline action buttons on rail cards");

    const blockedHit = host.querySelector('[data-local-assignment-issue="DEMOCOMPANY-44"] button.rc-title') as HTMLButtonElement | null;
    assert(blockedHit, "blocked card hit target exists");
    await React.act(async () => {
      blockedHit.click();
      await flush();
    });
    const drawerText = document.body.textContent ?? "";
    assert(drawerText.includes("Retry") && drawerText.includes("Cancel"), "blocked drawer renders HostedLocalAssignmentCard Retry & Cancel");

    // Close drawer, then open Reviews card and Mark reviewed
    const closeBtn = document.querySelector('[data-drawer="todo-detail"] button[aria-label*="Close"], .s-drawer button[aria-label*="Close"]') as HTMLButtonElement | null;
    if (closeBtn) {
      await React.act(async () => { closeBtn.click(); await flush(); });
    }
    const reviewHit = host.querySelector('[data-local-assignment-issue="DEMOCOMPANY-45"] button.rc-title') as HTMLButtonElement | null;
    assert(reviewHit, "review card hit target exists");
    await React.act(async () => {
      reviewHit.click();
      await flush();
    });
    const markReviewedBtn = [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Mark reviewed") as HTMLButtonElement | undefined;
    assert(markReviewedBtn, "review drawer shows Mark reviewed");
    await React.act(async () => {
      markReviewedBtn.click();
      await flush();
    });
    assert(isLocalAssignmentReviewed(useTodoLocalSnapshot(), g1), "Mark reviewed stores fingerprint");
    assert(toasts.some((msg) => msg.includes("DEMOCOMPANY-45")), "Mark reviewed triggers feedback toast");
    assert(!host.querySelector('[data-local-assignment-issue="DEMOCOMPANY-45"]'), "reviewed card leaves To do list");

    React.act(() => root.unmount());
    host.remove();
    resetTodoLocal();

    // 3. NotificationInbox integration: badge count, click opens issue, Mark all read, new toast after hydration
    const inboxPayload: Inbox = {
      human: { id: "human-demo-1", name: "Chris" },
      unread_total: 0,
      groups: [],
      preferences: { dm: true, mention: true, sound: false, preview: true, quiet: "off", zone: "UTC" },
      push: { available: false, public_key: null },
    };
    globalThis.fetch = async (input: RequestInfo | URL) => {
      const path = new URL(input instanceof Request ? input.url : String(input), "http://localhost").pathname;
      if (path === "/api/human-threads/notifications") {
        return new Response(JSON.stringify(inboxPayload), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      throw new Error(`Unexpected fetch ${path}`);
    };

    const bellHost = document.createElement("div");
    document.body.append(bellHost);
    const bellRoot = createRoot(bellHost);
    const bellIssues: string[] = [];

    const renderBell = async (todos: HostedLocalAssignmentTodo[], epoch = "e1") => {
      await React.act(async () => {
        bellRoot.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(
              NotificationToastProvider,
              null,
              React.createElement(NotificationInbox, {
                authEpoch: epoch,
                localAssignmentTodos: todos,
                onOpenIssue: (id: string) => bellIssues.push(id),
              }),
            ),
          ),
        );
        await flush();
      });
    };

    await renderBell(fixtureTodos, "e1");
    assert(bellHost.querySelector(".notification-count")?.textContent === "2", "bell badge counts 2 unread local assignments");
    // No toast on initial hydration
    assert(!document.body.querySelector(".notification-toast"), "no toast spammed on initial hydration");

    // New item arriving after hydration fires toast and increments badge to 3
    const arriving: HostedLocalAssignmentTodo = {
      issue_id: "DEMOCOMPANY-46",
      issue_title: "Resumed lane finished",
      project: "demo-company",
      category: "reviews",
      runner_label: "local · pi",
      assignment: {
        ...fixtureTodos[0]!.assignment,
        assignment_id: "hla_46000000-0000-4000-8000-000000000046",
        issue_id: "DEMOCOMPANY-46",
        text: "TURN_2_RESUMED",
      },
    };
    await renderBell([arriving, ...fixtureTodos], "e1");
    assert(bellHost.querySelector(".notification-count")?.textContent === "3", "bell badge increments to 3");
    assert(document.body.textContent?.includes("DEMOCOMPANY-46"), "toast surfaces newly arrived assignment");

    // Click bell -> click DEMOCOMPANY-46 alert -> opens issue & decrements count to 2
    const bellBtn = bellHost.querySelector("button.bell-button") as HTMLButtonElement | null;
    assert(bellBtn, "bell button exists");
    await React.act(async () => {
      bellBtn.click();
      await flush();
    });
    const alert46Btn = bellHost.querySelector('[data-local-assignment-alert="DEMOCOMPANY-46"] button') as HTMLButtonElement | null;
    assert(alert46Btn, "popover renders alert for DEMOCOMPANY-46");
    await React.act(async () => {
      alert46Btn.click();
      await flush();
    });
    assert(bellIssues[0] === "DEMOCOMPANY-46", "clicking alert navigates to issue");
    assert(bellHost.querySelector(".notification-count")?.textContent === "2", "clicking alert marks it read");

    // Open bell -> Mark all read -> clears remaining 2 alerts cleanly
    await React.act(async () => {
      bellBtn.click();
      await flush();
    });
    const markAllBtn = [...bellHost.querySelectorAll("button")].find((b) => b.textContent?.includes("Mark all read")) as HTMLButtonElement | undefined;
    assert(markAllBtn && !markAllBtn.disabled, "Mark all read is enabled");
    await React.act(async () => {
      markAllBtn.click();
      await flush();
    });
    assert(!bellHost.querySelector(".notification-count"), "Mark all read clears bell badge");
    assert(localAssignmentFingerprint(arriving).includes("hla_46000000"), "fingerprint helper exported cleanly");

    React.act(() => bellRoot.unmount());
    bellHost.remove();
    // Use the same requests and response envelope as the tenant Worker contract test.
    const { useDeferredOverview } = require("../src/lib/useDeferredOverview") as typeof import("../src/lib/useDeferredOverview");
    const { useResource } = require("../src/lib/useResource") as typeof import("../src/lib/useResource");
    const { NavList } = require("../src/ui/NavList") as typeof import("../src/ui/NavList");
    const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
    resetTodoLocal();
    const deferredHost = document.createElement("div");
    document.body.append(deferredHost);
    const deferredRoot = createRoot(deferredHost);
    const promises = Promise as typeof Promise & {
      withResolvers<T>(): { promise: Promise<T>; resolve: (value: T) => void };
    };
    const requests: Array<ReturnType<typeof promises.withResolvers<Response>>> = [];
    const reply = (body: unknown, status = 200) => new Response(JSON.stringify(body), {
      status, headers: { "Content-Type": "application/json" },
    });
    let summary: Promise<Response> | undefined;
    globalThis.fetch = async (input: RequestInfo | URL) => {
      const url = new URL(input instanceof Request ? input.url : String(input), "http://localhost");
      const endpoint = `${url.pathname}${url.search}`;
      if (endpoint === contract.summaryRequest && summary) return summary;
      if (endpoint === "/api/human-threads/notifications") {
        return reply({ ...inboxPayload, human: { ...inboxPayload.human, id: "human-demo-deferred" } });
      }
      assert(endpoint === contract.todosRequest, `unexpected request ${endpoint}`);
      const request = promises.withResolvers<Response>();
      requests.push(request);
      return request.promise;
    };
    function DeferredProbe({ enabled }: { enabled: boolean }) {
      const joined = useDeferredOverview(useResource(resources.overview), enabled);
      const count = useHomeCount(joined.data?.needs_me, 0, joined.data);
      return React.createElement(LocaleProvider, null,
        React.createElement(NotificationToastProvider, null,
          React.createElement(NotificationInbox, {
            authEpoch: "projection",
            localAssignmentTodos: joined.data?.local_assignment_todos,
            assignmentStatus: joined.assignmentRead?.status,
          }),
          React.createElement(NavList, {
            screen: "home",
            navHref: (route) => route.screen === "home" ? "/" : `/${route.screen}`,
            homeCount: count,
            homeCountPartial: joined.assignmentRead !== undefined,
          }),
          React.createElement(NeedsRail, { overview: joined, readOnly: false }),
        ),
      );
    }
    async function act(fn: () => void) {
      await React.act(async () => { fn(); await flush(); });
    }
    async function refreshSummary(body: Overview) {
      summary = Promise.resolve(reply(body));
      await act(() => { void resources.overview.refresh(); });
    }
    async function finish(index: number, body: unknown, status = 200) {
      const request = requests[index];
      assert(request, `deferred read ${index} exists`);
      await act(() => request.resolve(reply(body, status)));
    }
    const hasRows = () => Boolean(deferredHost.querySelector("[data-local-assignment-issue], [data-local-assignment-alert]"));
    const hasRetry = () => [...deferredHost.querySelectorAll("button")].some((button) => button.textContent?.trim() === "Retry");
    const navCount = () => deferredHost.querySelector('.navlink[aria-current="page"] .navbadge')?.textContent;
    await act(() => deferredRoot.render(React.createElement(DeferredProbe, { enabled: true })));
    await refreshSummary(overview.data!);
    assert(Number(requests.length) === 0 && hasRows(), "old Worker's inline response needs no second read");
    assert(navCount() === "2", "legacy rows populate the Home count");
    const deferredBell = deferredHost.querySelector<HTMLButtonElement>("button.bell-button");
    assert(deferredBell, "notifications rendered with the empty threads feed");
    await act(() => deferredBell.click());

    const lean: Overview = {
      ...overview.data!, local_assignment_todos: undefined, ...contract.summaryMarker,
      needs_me: [{ kind: "approval", audience: "operator", title: "Review the primary receipt", project: "demo-company", age: 30, command: "" }],
    };
    const pendingSummary = promises.withResolvers<Response>();
    summary = pendingSummary.promise;
    await act(() => { void resources.overview.refresh(); });
    assert(Number(requests.length) === 0, "held initial response cannot start a deferred read");
    await act(() => pendingSummary.resolve(reply(lean)));
    assert(Number(requests.length) === 1 && !hasRows(), "one marked response starts one read without using legacy rows");
    assert(deferredHost.querySelector(".notification-popover")?.textContent?.includes("Loading assignments"), "the open inbox shows pending instead of a false all-clear");
    assert(!deferredHost.querySelector(".notification-empty"), "partial data has no final inbox empty state");
    assert(navCount() === "1+" && deferredHost.querySelector(".needbtn .chip")?.textContent === "1+", "primary Home and Activity badges retain known work as partial");

    await refreshSummary({ ...lean, generated_at: 2 });
    assert(Number(requests.length) === 1, "a new Overview coalesces behind the one pending read");
    await finish(0, contract.emptyTodos);
    assert(Number(requests.length) === 2 && !hasRows(), "superseded empty data was never published");
    assert(!deferredHost.querySelector(".notification-empty") && navCount() === "1+", "superseded data does not resolve partial state");
    const readyRows = { local_assignment_todos: [arriving, ...fixtureTodos] };
    await finish(1, readyRows);
    assert(navCount() === "4", "the ready Home badge combines known work and the resolved projection");
    assert(deferredHost.querySelector("[data-local-assignment-issue='DEMOCOMPANY-45']"), "resolved projection reaches the rail");
    assert(deferredHost.querySelector("[data-local-assignment-alert='DEMOCOMPANY-45']"), "resolved projection reaches the inbox");
    assert(deferredHost.querySelector(".notification-count")?.textContent === "3", "inbox badge counts those same rows");
    assert(document.body.querySelector(".notification-toast")?.textContent?.includes("DEMOCOMPANY-46"), "new assignment created a visible alert");

    const detail = () => document.querySelector('[data-drawer="todo-detail"]');
    const openDetail = deferredHost.querySelector<HTMLButtonElement>('[data-local-assignment-issue="DEMOCOMPANY-45"] .rc-title');
    assert(openDetail, "clickable assignment detail");
    await act(() => openDetail.click());
    assert(detail()?.textContent?.includes("DEMOCOMPANY-45"), "selected detail shows the admitted assignment");
    await refreshSummary({ ...lean, generated_at: 3 });
    assert(!document.body.querySelector(".notification-toast") && !hasRows(), "refresh retires prior rows and assignment toasts while proving authority");
    assert(detail()?.textContent?.includes("Loading assignments") && !detail()?.textContent?.includes("DEMOCOMPANY-45"), "open drawer stays mounted without old private contents");
    await finish(2, readyRows);
    assert(detail()?.textContent?.includes("DEMOCOMPANY-45"), "same-generation assignment restores the open drawer");

    await refreshSummary(lean);
    await finish(3, {});
    assert(deferredHost.textContent?.includes("Assignments unavailable") && !hasRows() && !detail(), "malformed envelope drops private content and closes the detail");
    const retry = [...deferredHost.querySelectorAll("button")].find((button) => button.textContent?.trim() === "Retry");
    assert(retry, "a malformed response can be retried from the rail");
    summary = Promise.resolve(reply(lean));
    await act(() => retry.click());
    await finish(4, { local_assignment_todos: [{ ...fixtureTodos[0]!, assignment: { state: "result", text: {} } }] });
    assert(deferredHost.textContent?.includes("Assignments unavailable") && !hasRows(), "malformed assignment fields never reach the consumers");
    await refreshSummary(lean);
    await finish(5, { local_assignment_todos: [{ ...fixtureTodos[0]!, assignment: { ...fixtureTodos[0]!.assignment, state: "running" } }] });
    assert(deferredHost.textContent?.includes("Assignments unavailable") && !hasRows(), "running cannot be presented as a finished review");
    for (const [status, code] of [[409, "tenant_placement_changed"], [503, "capability_unavailable"]] as const) {
      const index = requests.length;
      await refreshSummary(lean);
      await finish(index, { error: { code, message: "Cannot verify owner" } }, status);
      assert(!hasRows() && requests.length === index + 1, `proof outage ${status} drops rows and does not retry the old summary`);
      await act(() => deferredRoot.render(React.createElement(DeferredProbe, { enabled: false })));
      await act(() => deferredRoot.render(React.createElement(DeferredProbe, { enabled: true })));
      assert(requests.length === index + 1, `private Home round trip keeps the fresh-Overview requirement after ${status}`);
      await refreshSummary(lean);
      await finish(index + 1, readyRows);
      assert(hasRows(), `a fresh same-session Overview after ${status} recovers the projection`);
    }
    const refused = requests.length;
    await refreshSummary(lean);
    await finish(refused, { error: { code: "member_role", message: "Not an owner" } }, 403);
    assert(!hasRows() && !hasRetry() && navCount() === "1+", "definitive refusal keeps only known non-assignment work");
    summary = Promise.resolve(reply({ error: { code: "member_role", message: "Not an owner" } }, 403));
    await act(() => { void resources.overview.refresh(); });
    await refreshSummary(lean);
    assert(requests.length === refused + 1 && !hasRows(), "an Overview refusal and later success do not clear this session's refusal latch");

    await act(() => { resetPrivateSession(); allowPrivateReads(); });
    await act(() => deferredRoot.render(React.createElement(DeferredProbe, { enabled: false })));
    const last = requests.length;
    await refreshSummary(lean);
    assert(requests.length === last, "private or demoted views do not dispatch the owner request");
    await act(() => deferredRoot.render(React.createElement(DeferredProbe, { enabled: true })));
    assert(requests.length === last + 1, "workspace-wide consumers can use the existing marked Overview");
    await act(() => deferredRoot.render(React.createElement(DeferredProbe, { enabled: false })));
    await act(() => deferredRoot.render(React.createElement(DeferredProbe, { enabled: true })));
    assert(requests.length === last + 1, "switching through private Home does not fork the in-flight proof");
    await act(() => resetPrivateSession());
    await finish(last, { local_assignment_todos: fixtureTodos });
    assert(resources.localAssignmentTodos.get().data === null && !hasRows(), "late response cannot repopulate a retired session");
    React.act(() => deferredRoot.unmount());
    deferredHost.remove();
    resetPrivateSession();
    console.log("homeLocalAssignmentUpdates checks passed");
  } finally {
    globalThis.fetch = originalFetch;
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
