/** Exercise the Agents screen, scoped views and detail read failures with real API shapes. */
declare function require(name: string): any;
const { Window } = require("happy-dom");
const win = new Window({ url: "http://localhost/agents" });
for (const name of [
  "window",
  "document",
  "Node",
  "Element",
  "HTMLElement",
  "HTMLInputElement",
  "HTMLSelectElement",
  "SVGElement",
  "navigator",
  "MutationObserver",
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
for (const name of ["addEventListener", "removeEventListener"])
  Object.defineProperty(globalThis, name, {
    value: win[name].bind(win),
    configurable: true,
  });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const loader = require("module");
const originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons")
    return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
const React = require("react") as typeof import("react");
const { createRoot } =
  require("react-dom/client") as typeof import("react-dom/client");
const { seatStatus } = require("../src/features/agents/SeatCard") as typeof import("../src/features/agents/SeatCard");
const { profileMatchesFilter, profileMatchesSearch, profileWork } = require("../src/features/agents/agentView") as typeof import("../src/features/agents/agentView");
const Agents = (
  require("../src/features/agents/Agents") as typeof import("../src/features/agents/Agents")
).default;
const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
type Agent = import("../src/lib/types").Agent;
type AgentDetail = import("../src/lib/types").AgentDetail;
type IssueCard = import("../src/lib/types").IssueCard;
const base: Agent = {
  alias: "dev",
  provider: "pi",
  endpoint_kind: "pty",
  role: "Developer",
  state: "idle",
  group: "pm",
  group_root: false,
  tasks: [],
  running: 0,
  queued: 0,
  unknown: 0,
  parked: 0,
  fenced: false,
  on: [],
};
const fresh = { by_issue: {}, profiles: [], refresh_error: false, snapshot_age_secs: 0, stale: false };
const agents: Agent[] = [
  {
    ...base,
    alias: "dev",
    running: 1,
    state: "busy",
    last_activity: 1790562108.64,
    on: ["DEMO-12"],
    tasks: [
      {
        task: "t12",
        issue: "DEMO-12",
        title: "Account settings",
        task_state: "running",
        job: "j12",
        job_state: "running",
      },
    ],
  },
  {
    ...base,
    alias: "blocked",
    fenced: true,
    unknown: 1,
    recovery:
      "Outcome unknown. Inspect before reconciling. Do not resume twice.",
    resume: "cadence agent resume blocked",
    model_reported: "reported-model",
    model_configured: "configured-model",
    model_selection: { source: "role_default", revision: 0, lookup_role: "qa" },
    effort_reported: "high",
    quota: { state: "available", remaining: 0, limit: 100 },
  },
  { ...base, alias: "owner", state: "waiting_input", queued: 1, last_activity: "not-a-time" },
  { ...base, alias: "stopped", state: "stopped" },
  { ...base, alias: "inbox", provider: "inbox", inbox: true, queued: 840 },
  { ...base, alias: "foreign", running: 1, on: ["SITE-8"] },
];
const issues: IssueCard[] = [
  {
    id: "DEMO-12",
    project: "demo",
    title: "Account settings",
    status: "doing",
    owner: "dev",
  },
  {
    id: "DEMO-13",
    project: "demo",
    title: "Review",
    status: "review",
    owner: "owner",
  },
  {
    id: "SITE-8",
    project: "site",
    title: "Content",
    status: "doing",
    owner: "foreign",
  },
] as IssueCard[];
let failDetail = true;
let detailNotServed = false;
let detailNotServedCode = "not_implemented";
let releaseDetail: (() => void) | null = null;
let holdDetail = false;
const reads: string[] = [];
const threadReads: string[] = [];
let viewerIsOperator: boolean | null = true;
let viewerHosted = false;
let rolesPayload: unknown = null;
let rolesGate: Promise<void> | null = null;
let accessPayload: unknown = null;
globalThis.fetch = async (input, init) => {
  if (init?.method && init.method !== "GET")
    throw new Error("Agents must not write");
  const path = new URL(String(input), "http://localhost").pathname;
  if (path.startsWith("/api/threads/")) {
    threadReads.push(path);
    return new Response(JSON.stringify({ entries: [], cursor: 0, more_before: false }), {
      headers: { "Content-Type": "application/json" },
    });
  }
  reads.push(path);
  // A board that predates the CAD-2419 workspace skill library.
  if (path.startsWith("/api/workspace-skills")) return new Response(JSON.stringify({ error: { code: "not_found", message: "Not found" } }), { status: 404 });
  if (path === "/api/agent-roles") {
    if (rolesGate) await rolesGate;
    return rolesPayload
      ? new Response(JSON.stringify(rolesPayload), { headers: { "Content-Type": "application/json" } })
      : new Response(JSON.stringify({ error: "Roles unavailable" }), { status: 503 });
  }
  if (path.endsWith("/access") && !detailNotServed) {
    return accessPayload
      ? new Response(JSON.stringify(accessPayload), { headers: { "Content-Type": "application/json" } })
      : new Response(JSON.stringify({ error: "Access unavailable" }), { status: 503 });
  }
  if (holdDetail)
    await new Promise<void>((resolve) => {
      releaseDetail = resolve;
    });
  if (detailNotServed)
    return new Response(JSON.stringify({ ok: false, error: { code: detailNotServedCode, message: "This isn't available in this workspace." } }), {
      status: 501,
    });
  if (failDetail)
    return new Response(JSON.stringify({ error: "Detail unavailable" }), {
      status: 503,
    });
  const alias = decodeURIComponent(path.split("/").pop()!);
  const a = agents.find((a) => a.alias === alias)!;
  const { role, tasks, ...runtime } = a;
  const detail: AgentDetail = {
    agent: {
      ...runtime,
      role: role ?? undefined,
      tasks: tasks?.map((t) => t.task),
      enabled: true,
      session_id: `session-${alias}`,
      instructions: "Synthetic instructions",
    } as AgentDetail["agent"],
    queued: a.queued,
    unknown: a.unknown,
    running: [],
    events: [],
    fenced: a.fenced,
    recovery: a.recovery,
    resume: a.resume,
    on: a.on,
  };
  return new Response(JSON.stringify(detail), {
    headers: { "Content-Type": "application/json" },
  });
};
function assert(value: unknown, what: string): asserts value {
  if (!value) throw new Error(what);
}
const host = document.createElement("div");
document.body.append(host);
const root = createRoot(host);
const loaded = <T>(data: T): import("../src/lib/cache").ResourceState<T> => ({
  data,
  status: "ok",
  error: null,
  asOf: Date.now(),
  inFlight: false,
});
let open: string | null = null;
let tab: import("../src/features/agents/agentTabModel").AgentTab = "overview";
let recruiting = false;
let state = loaded<import("../src/lib/types").AgentsPayload>({
  daemon: "reachable",
  agents,
  ...fresh,
  totals: null,
});
let issueState = loaded(issues);
const flush = async () => {
  await React.act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
};
async function render() {
  await React.act(() =>
    root.render(
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(LocaleProvider, null, React.createElement(Agents, {
        key: `${viewerIsOperator}`,
        operator: viewerIsOperator,
        onRetryAccess: () => {},
        hostedBoard: viewerHosted,
        state,
        issues: issueState,
        open,
        tab,
        recruit: recruiting,
        ask: false,
        onAsk: () => {},
        onOpenAgent: (alias) => {
          open = alias;
          tab = "overview";
        },
        onTab: (next) => {
          tab = next;
        },
        onToast: () => {},
        onRecruit: (on) => {
          recruiting = on;
        },
        onOpenIssue: () => {},
        onRetry: () => {},

      })),
      }),
    ),
  );
  await flush();
}
function button(label: string) {
  const b = Array.from(host.querySelectorAll("button")).find(
    (b) =>
      b.textContent?.trim() === label || b.getAttribute("aria-label") === label,
  );
  assert(b, `button ${label} exists`);
  return b;
}
async function click(label: string) {
  await React.act(() => button(label).click());
  await flush();
}
function aliases() {
  return Array.from(host.querySelectorAll(".rc-seats .rc-seat .t"))
    .filter((b) => !b.closest(".ag-folded"))
    .map((b) => b.textContent);
}
async function search(value: string) {
  const input = host.querySelector<HTMLInputElement>("#agents-search");
  assert(input, "native search exists");
  const setter = Object.getOwnPropertyDescriptor(
    win.HTMLInputElement.prototype,
    "value",
  )!.set!;
  await React.act(() => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
async function main() {
  await render();
  assert(!host.querySelector(".ag-seg"), "the sidebar's groups replace the status filters");
  assert(
    aliases().join() === "blocked,owner,dev,foreign",
    "current agents list attention first, then working, in one flat grid",
  );
  // CAD-1772: a plain Idle is grey; the master reads Ready (green) and always leads the roster.
  assert(seatStatus({ ...base, alias: "idler" }, (x: string) => x).tone === "ink", "plain Idle is the ink tone");
  assert(seatStatus({ ...base, alias: "master" }, (x: string) => x).text === "Ready", "the master at rest is Ready");
  state = loaded({ daemon: "reachable", agents: [...agents, { ...base, alias: "master" }], totals: null, ...fresh });
  await render();
  assert(aliases()[0] === "master", "the master is always the first seat");
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  await render();
  // CAD-1772: compact seat cards, no stat tiles, no project scope.
  assert(host.querySelectorAll(".agents-triage-cell").length === 0, "the five stat tiles are gone");
  assert(host.querySelector(".ag-toolbar .ag-search"), "narrow widths keep a search above the cards");
  assert(!Array.from(host.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Message"), "seat cards carry no inline Message button");
  assert(
    Array.from(host.querySelectorAll(".rc-seat")).find((row) => row.textContent?.includes("owner"))?.textContent?.includes("1 queued"),
    "the queue rides the status row as the one small badge",
  );
  assert(
    Array.from(host.querySelectorAll(".rc-seat")).find((row) => row.textContent?.includes("dev"))?.textContent?.includes("Working on DEMO-12"),
    "a working seat names its issue in the one-line status",
  );
  assert(
    Array.from(host.querySelectorAll(".rc-seat")).find((row) => row.textContent?.includes("blocked"))?.textContent?.includes("Attention"),
    "a fenced seat reads Attention in its status line",
  );
  // CAD-2010: a profile card is one status line; its commands live in details.
  const profile = { id: "ap_1", alias: "Developer", role: "worker", team_role: "worker", catalogue: null, look: null, job: "Ship it", model: "inherit", runtimes: [] };
  const card = (over: Partial<IssueCard>) => ({ ...issues[0], owner: "Developer", container: false, ...over }) as IssueCard;
  assert(profileWork(profile, []) === null, "no owned issue names no work");
  assert(
    profileWork(profile, [card({ id: "DEMO-1", status: "done", created: "2026-01-01" }), card({ id: "DEMO-2", status: "backlog", created: "2026-01-02" }), card({ id: "DEMO-3", status: "done", created: "2026-01-03" }), card({ id: "DEMO-4", status: "doing", created: "2026-01-04", owner: "someone" })])?.id === "DEMO-2",
    "the newest open owned issue wins over a newer finished one and another owner's",
  );
  const finished = profileWork(profile, [card({ id: "DEMO-1", status: "done", created: "2026-01-01" }), card({ id: "DEMO-3", status: "dropped", created: "2026-01-03" })]);
  assert(finished?.id === "DEMO-3" && finished.state === "last", "with nothing open the newest closed issue is the last work");
  const owned = [card({ id: "DEMO-2", status: "doing", created: "2026-01-02", title: "Owned" })];
  const claimed = (state: string, id = "DEMO-9") => ({ ...profile, latest_claim: { issue_id: id, state } });
  assert(profileWork(claimed("running"), owned)?.state === "working", "a running claim wins over an open owned issue");
  assert(profileWork(claimed("blocked"), owned)?.state === "blocked", "a blocked claim reads blocked");
  assert(profileWork(claimed("queued"), owned)?.state === "waiting", "a queued claim reads waiting");
  assert(profileWork(claimed("result"), owned)?.id === "DEMO-2", "an ended claim does not outrank open owned work");
  const ended = profileWork(claimed("failed"), []);
  assert(ended?.id === "DEMO-9" && ended.state === "last" && ended.title === undefined, "an ended claim outside the list is the last work, by id alone");
  for (const bad of [{ state: "running" }, { issue_id: 7, state: "running" }, { issue_id: "", state: "running" }, "x", 7, [], {}, { issue_id: "DEMO-9", state: "paused" }, { issue_id: "DEMO-9", state: "constructor" }]) {
    const malformed = { ...profile, latest_claim: bad } as unknown as typeof profile;
    assert(profileWork(malformed, []) === null, `a malformed or unknown claim names no work: ${JSON.stringify(bad)}`);
    assert(profileWork(malformed, owned)?.state === "open", `owned work still shows beside a bad claim: ${JSON.stringify(bad)}`);
    assert(profileMatchesFilter(malformed, "idle"), `a bad claim doesn't move the filter: ${JSON.stringify(bad)}`);
  }
  const inFilter = (state: string, filter: Parameters<typeof profileMatchesFilter>[1]) => profileMatchesFilter(claimed(state), filter);
  assert(inFilter("running", "working") && !inFilter("running", "idle"), "a running claim files under Working, not Idle");
  assert(inFilter("blocked", "attention") && !inFilter("blocked", "idle"), "a blocked claim files under Needs attention");
  assert(!inFilter("queued", "idle") && inFilter("queued", "current"), "a waiting claim is not idle and stays in Current");
  assert(inFilter("result", "idle") && !inFilter("result", "working"), "an ended claim reads idle");
  assert(profileMatchesSearch(claimed("running", "DEMO-9"), "demo-9"), "search finds the claimed issue id printed on the card");
  assert(profileWork(claimed("running", "DEMO-2"), owned)?.title === "Owned", "a claim takes its title from the issue list");
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh, profiles: [profile] });
  await render();
  const seat = () => Array.from(host.querySelectorAll(".rc-seat")).find((row) => row.textContent?.includes("Developer"))!;
  assert(seat().textContent?.includes("Idle · no runtime"), "a profile with no owned work reads Idle");
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh, profiles: [{ ...profile, latest_claim: { issue_id: "DEMO-9", state: "running" } }] });
  await render();
  assert(seat().textContent?.includes("Working on DEMO-9"), "a running claim reads on the card");
  const sideProfile = Array.from(host.querySelectorAll(".ag-side-row")).find((row) => row.textContent?.includes("Developer"));
  assert(sideProfile?.textContent?.includes("Working on DEMO-9"), "the sidebar reads a live claim as the card does");
  assert(
    sideProfile?.parentElement?.querySelector(".ag-side-group")?.textContent?.startsWith("Working"),
    "a working profile sits under Working, not Not running",
  );
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh, profiles: [profile] });
  await render();
  assert(!host.querySelector(".rc-seats .rc-connect") && !host.querySelector(".rc-seats")?.textContent?.includes("cadence "), "the card prints no commands");
  await click("Open agent Developer");
  await render();
  assert(open === "Developer", "a profile opens on the same agent route as any agent");
  assert(!document.querySelector('[data-drawer="hire"]'), "the drawer is gone");
  assert(host.querySelector(".ag-chat") === null && !host.querySelector("[data-composer]"), "agents view renders zero duplicate chat composer");
  assert(host.querySelector("main.agents-page [role='tablist']"), "a hired profile opens directly onto its agent tabs");
  assert(host.querySelector(".ap-tab[aria-selected='true']")?.textContent === "Overview", "Overview is the default selected tab");
  assert(host.textContent?.includes("cadence agent context ap_1"), "Overview includes runtime connection commands");
  assert(!reads.includes("/api/agents/Developer"), "a profile is not read as a registered agent");
  const overviewPanel = host.querySelector("#ap-panel");
  assert(overviewPanel?.textContent?.includes("Ship it") && overviewPanel?.textContent?.includes("Model"), "Overview holds the job and model");
  open = null;
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  await render();
  const sideRows = () => Array.from(host.querySelectorAll(".ag-side-row .t")).map((t) => t.textContent);
  assert(sideRows().length === 7, "the sidebar keeps stopped workers and mailboxes discoverable, under Overview");
  const foldedGroups = Array.from(host.querySelectorAll(".ag-side details summary")).map((g) => g.textContent);
  assert(foldedGroups.join().includes("Stopped") && foldedGroups.join().includes("Mailboxes"), "stopped agents and mailboxes fold");
  assert(!Array.from(host.querySelectorAll(".ag-side-group")).some((g) => g.textContent?.startsWith("Idle")), "an empty group does not appear");
  await search("SETTINGS");
  assert(aliases().join() === "dev", "task search is case insensitive");
  await search("does not exist");
  assert(
    host.textContent?.includes("No agents match “does not exist”."),
    "no match copy is explicit",
  );
  await search("");
  // Agents are the team's, not a project's: a project in the URL state does not filter them.
  await render();
  assert(aliases().length === 4, "the roster lists the team regardless of project");
  await click("Open agent blocked");
  await render();
  const channelLink = Array.from(host.querySelectorAll("a")).find((a) => a.textContent?.includes("Mention in channel"));
  assert(
    host.querySelector("main.agents-page h1")?.textContent === "blocked" &&
      !host.querySelector(".ag-chat") &&
      !host.querySelector("[data-composer]") &&
      threadReads.length === 0 &&
      channelLink?.getAttribute("href") === "/threads",
    "a live agent opens directly onto its consolidated Overview with a Mention in channel link and zero duplicate chat",
  );
  assert(
    host.querySelector("main.agents-page")?.textContent?.includes("Some details aren’t available") &&
      !host.querySelector("main.agents-page [role='alert']"),
    "a detail failure is a quiet line, not an alert",
  );
  tab = "settings";
  await render();
  assert(host.querySelector("main.agents-page [role='tablist']"), "the profile keeps its tabs");
  assert(!document.querySelector("[data-drawer]")?.textContent?.includes("Figures"), "unknown stats show no tiles of dashes");
  const text = document.body.textContent!;
  for (const evidence of [
    agents[1].recovery!,
    agents[1].resume!,
    "reported-model",
    "configured configured-model",
    "role default · lookup qa · revision 0",
    "effort high",
    "blocked",
    "0 remaining",
  ]) {
    assert(
      text.includes(evidence),
      `failed detail retains observed evidence: ${evidence}`,
    );
  }
  assert(
    reads.includes("/api/agents/blocked"),
    "detail reads exact alias route",
  );
  failDetail = false;
  await click("Retry");
  assert(
    document.body.textContent?.includes("session-blocked") &&
      !document.body.textContent?.includes("Some details aren’t available"),
    "retry replaces failure with details",
  );
  // An open drawer keeps Esc for itself: the page stays where it is.
  await React.act(() =>
    document.body.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  assert((tab as string) !== "overview", "Escape closes the drawer, not the page");
  tab = "skills";
  await render();
  assert(!document.querySelector("[data-drawer]"), "the settings drawer closes with its section");
  assert(host.querySelectorAll(".ap-mrow").length === 7, "skills are rows");
  await React.act(() => host.querySelector<HTMLElement>(".ap-mrow")!.click());
  assert(document.querySelector("[data-drawer='agent-item']")?.textContent?.includes("Source"), "a row opens one drawer with its details");
  assert(!host.querySelector(".ap-rows")?.textContent?.includes("Source"), "details live in the drawer, not the row");
  // The gear opens over the section you are on, and stays out of the URL.
  tab = "history";
  await render();
  await React.act(() => button("Agent settings")!.click());
  assert(document.querySelector("[data-drawer='agent-settings']"), "the gear opens the settings drawer");
  assert((tab as string) === "history" && host.querySelector(".ap-tab[aria-selected='true']")?.textContent === "History", "the gear keeps the current section");
  await React.act(() =>
    document.body.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  assert((tab as string) === "history", "closing the gear keeps the current section");
  const closingSettings = document.querySelector("[data-drawer][data-closing]");
  if (closingSettings) await React.act(async () => { closingSettings.dispatchEvent(new Event("transitionend", { bubbles: true })); });
  await render();
  await React.act(() =>
    document.body.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  assert((tab as string) === "overview", "Escape on a profile section returns to the conversation");
  await render();
  await React.act(() =>
    document.body.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  assert(open === null, "Escape on the conversation leaves the agent page");
  await render();
  assert(
    button("Open agent blocked") && host.querySelector(".rc-seats"),
    "leaving the page returns to the roster",
  );
  holdDetail = true;
  await click("Open agent dev");
  await render();
  assert(
    host
      .querySelector("[role='status']")
      ?.textContent?.includes("Loading agent details"),
    "detail loading is announced",
  );
  open = "stopped";
  tab = "settings";
  holdDetail = false;
  await render();
  assert(
    host.querySelector("main.agents-page h1")?.textContent === "stopped",
    "switching alias resets the page identity",
  );
  await React.act(async () => releaseDetail!());
  await flush();
  assert(
    document.querySelector("[data-drawer='agent-settings']")?.textContent?.includes("session-stopped") &&
      !document.body.textContent?.includes("session-dev"),
    "late old detail cannot cross into another alias",
  );
  open = null;
  state = { ...state, status: "stale", error: "Refresh unavailable" };
  await render();
  assert(
    host.textContent?.includes("stale") && aliases().length === 4,
    "stale payload stays visible",
  );
  state = loaded({ daemon: "reachable", agents: [agents[3], agents[4]], totals: null, ...fresh });
  await render();
  assert(host.textContent?.includes("No current agents") && aliases().length === 0, "only stopped agents and mailboxes yield a clear current-view empty state");
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  issueState = {
    ...issueState,
    data: null,
    status: "failed",
    error: "Issues unavailable",
  };
  await render();
  assert(
    aliases().length === 4 && !host.textContent?.includes("assignments could not be loaded"),
    "a missing issue index never hides the team: agents are not project-scoped",
  );
  state = { ...state, data: null, status: "loading" };
  await render();
  assert(
    host.textContent?.includes("Loading agents…") &&
      !host.textContent?.includes("0 across all projects"),
    "unloaded agent collection is not an empty collection",
  );
  // CAD-2054 review: who may see a conversation, and what each page claims.
  failDetail = false;
  issueState = loaded(issues);
  const pageText = () => host.querySelector("main.agents-page")?.textContent ?? "";
  // A board that isn't answering keeps its last data on screen and takes no writes.
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  open = "stopped";
  tab = "instructions";
  await render();
  await flush();
  const box = () => host.querySelector<HTMLTextAreaElement>("#ap-panel textarea");
  assert(box()?.value === "Synthetic instructions" && !box()!.readOnly, "an operator can edit instructions on a live board");
  const type = async (text: string) => {
    const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box()!), "value")!.set!;
    await React.act(async () => {
      setter.call(box()!, text);
      box()!.dispatchEvent(new window.Event("input", { bubbles: true }));
    });
  };
  await type("An unsaved draft");
  tab = "skills";
  await render();
  tab = "instructions";
  await render();
  assert(box()?.value === "An unsaved draft", "a draft survives a trip through another section");
  assert(Array.from(host.querySelectorAll("#ap-panel button")).some((b) => b.textContent === "Save"), "the kept draft can still be saved");
  await type("Synthetic instructions");
  // Context is always there; Save and Discard are the change.
  const writes = () => Array.from(host.querySelectorAll("#ap-panel button")).filter((b) => ["Save", "Discard", "Reset to role"].includes(b.textContent ?? ""));
  assert(writes().length === 0, "text back at what is saved is no longer a change");
  const gearButton = host.querySelector<HTMLButtonElement>("button[aria-label='Agent settings']");
  assert(gearButton, "the gear is on the page");
  await React.act(() => gearButton.click());
  assert(document.querySelector("[data-drawer='agent-settings']"), "the gear opens its drawer");
  tab = "overview";
  await render();
  tab = "instructions";
  await render();
  assert(!document.querySelector("[data-drawer='agent-settings']"), "returning to Overview closes the gear, so coming back doesn't reopen it");
  state = { ...state, status: "stale", error: "Refresh unavailable" };
  await render();
  assert(box()?.value === "Synthetic instructions" && box()!.readOnly, "a stale board keeps the text and takes no edit");
  assert(writes().length === 0, "a stale board offers no write action");
  assert(host.querySelector("#ap-panel")?.textContent?.includes("The board isn’t answering, so instructions are read-only for now."), "a stale board says why the text is read-only");
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  viewerIsOperator = false;
  open = "dev";
  tab = "overview";
  threadReads.length = 0;
  await render();
  assert(!host.querySelector("[data-composer]"), "a non-operator gets no composer on /agents");
  assert(
    Array.from(host.querySelectorAll("a")).find((a) => a.textContent?.includes("Mention in channel"))?.getAttribute("href") === "/threads",
    "a non-operator Mention in channel CTA links to /threads rather than a ?dm= operator route",
  );
  assert(threadReads.length === 0, "a non-operator does not read an agent's conversation on /agents");
  viewerHosted = true;
  await render();
  assert(!host.querySelector("[data-composer]") && threadReads.length === 0, "a hosted member sees Overview cleanly with zero thread reads");
  viewerHosted = false;
  viewerIsOperator = true;
  state = { ...state, data: null, status: "loading" };
  threadReads.length = 0;
  await render();
  assert(!host.querySelector("[data-composer]") && threadReads.length === 0, "nothing is read or offered before the roster answers");
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  open = "inbox";
  await render();
  assert(pageText().includes("mailbox") && !host.querySelector("[data-composer]"), "a mailbox has no composer or tabs");
  const withProfile = { id: "ap_2", alias: "Writer", role: "worker", team_role: "worker", catalogue: null, look: null, job: "Write", model: "inherit", runtimes: [] } as unknown as import("../src/lib/types").HiredProfile;
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh, profiles: [withProfile] });
  open = "Writer";
  tab = "settings";
  reads.length = 0;
  await render();
  assert(host.querySelector("main.agents-page h1")?.textContent === "Writer" && !host.textContent?.includes("Loading agent details"), "a section link on a profile reaches that section, not a stuck read");
  const notes = () => document.querySelector("[data-drawer='agent-settings']")?.textContent ?? "";
  assert(notes().includes("agents/Writer/knowledge"), "a profile without a named root keeps its alias folder");
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh, profiles: [{ ...withProfile, wiki_root: "agents/ap_2" }] });
  await render();
  assert(notes().includes("agents/ap_2/knowledge"), "the notes link follows the folder the board names");
  for (const [section, says] of [["instructions", "Write"], ["skills", "No skills are recorded"], ["tools", "cadence"], ["history", "no runtime"]] as const) {
    tab = section;
    await render();
    assert(host.querySelector("#ap-panel")?.textContent?.includes(says), `a hosted profile reaches ${section}`);
  }
  assert(!reads.includes("/api/agents/Writer"), "a profile is still not read as an agent");
  tab = "overview";
  const cloudAgent = { ...base, alias: "cloudy", provider: "agenticos-cloud", endpoint_kind: "cloud" } as Agent;
  state = loaded({ daemon: "reachable", agents: [...agents, cloudAgent], totals: null, ...fresh });
  open = "cloudy";
  await render();
  const cloudPage = pageText();
  assert(!cloudPage.includes("Doing now") && !cloudPage.includes("MCP & tools"), "a conversational-only cloud agent claims no local work panels");
  open = "dev";
  state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  viewerIsOperator = null;
  threadReads.length = 0;
  await render();
  assert(pageText().includes("couldn’t confirm your access"), "an unanswered access check reports access uncertainty");
  assert(!host.querySelector("[data-composer]") && threadReads.length === 0, "an unanswered access check grants nothing");
  tab = "instructions";
  await render();
  assert(
    box()?.readOnly === true && host.querySelector("#ap-panel")?.textContent?.includes("We couldn’t confirm your access") === true,
    "read-only instructions under an unanswered access check say why",
  );
  tab = "overview";
  viewerIsOperator = true;
  // A roster that failed on a fresh mount claims nothing about the agent.
  failDetail = true;
  await React.act(() => root.unmount());
  const freshHost = document.createElement("div");
  document.body.append(freshHost);
  const freshRoot = createRoot(freshHost);
  const failedRoster = { data: null, status: "failed", error: "Unavailable", asOf: null, inFlight: false } as unknown as typeof state;
  const mountFresh = async (alias: string, section: typeof tab) => {
    await React.act(() =>
      freshRoot.render(
        React.createElement(NavigationProvider, {
          adapter: hostNavigation,
          children: React.createElement(LocaleProvider, null, React.createElement(Agents, {
            key: `${alias}:${section}`,
            operator: true,
            onRetryAccess: () => {},
            hostedBoard: false,
            state: failedRoster,
            issues: issueState,
            open: alias,
            tab: section,
            recruit: false,
            ask: false,
            onAsk: () => {},
            onOpenAgent: () => {},
            onTab: () => {},
            onToast: () => {},
            onRecruit: () => {},
            onOpenIssue: () => {},
            onRetry: () => {},
          })),
        }),
      ),
    );
    await flush();
    await flush();
  };
  await mountFresh("owner", "history");
  assert(!freshHost.textContent?.includes("Loading agent details"), "a failed roster does not leave details loading forever");
  assert(freshHost.textContent?.includes("Some details aren’t available"), "a failed roster still reports the detail failure, with its Retry");
  assert(!freshHost.textContent?.includes("Nothing right now") && !freshHost.textContent?.includes("Nothing queued"), "a failed roster claims nothing about an agent's work");
  await mountFresh("foreign", "overview");
  assert(freshHost.textContent?.includes("Could not load agents") && !freshHost.textContent?.includes("Loading agent details"), "the page gives one answer, with no loading line beside the failure");
  const failedPanel = freshHost.querySelector("#ap-panel")?.textContent ?? "";
  assert(failedPanel.includes("Agent details are unavailable."), "the Overview panel says its details could not be read");
  for (const empty of ["Nothing queued.", "No results yet.", "No events yet.", "no role text"])
    assert(!failedPanel.includes(empty), `the panel claims nothing about unread details: ${empty}`);
  await React.act(() => freshRoot.unmount());
  freshHost.remove();
  // A board that answers 501 keeps no details: permanent, so nothing to retry.
  detailNotServed = true;
  failDetail = false;
  const servedHost = document.createElement("div");
  document.body.append(servedHost);
  const servedRoot = createRoot(servedHost);
  const mountServed = async (alias: string, section: typeof tab, roster: typeof state, operator = true, hostedBoard = true) => {
    await React.act(() =>
      servedRoot.render(
        React.createElement(NavigationProvider, {
          adapter: hostNavigation,
          children: React.createElement(LocaleProvider, null, React.createElement(Agents, {
            key: `${alias}:${section}:${roster.status}:${operator}:${hostedBoard}`,
            operator,
            onRetryAccess: () => {},
            hostedBoard,
            state: roster,
            issues: issueState,
            open: alias,
            tab: section,
            recruit: false,
            ask: false,
            onAsk: () => {},
            onOpenAgent: () => {},
            onTab: () => {},
            onToast: () => {},
            onRecruit: () => {},
            onOpenIssue: () => {},
            onRetry: () => {},
          })),
        }),
      ),
    );
    await flush();
    await flush();
  };
  const liveRoster: typeof state = loaded({ daemon: "reachable", agents, totals: null, ...fresh });
  await mountServed("dev", "overview", liveRoster);
  const servedPanel = servedHost.querySelector("#ap-panel")?.textContent ?? "";
  const NOT_RECORDED = "This board doesn’t record agent history.";
  assert(servedPanel.split(NOT_RECORDED).length === 2, "a 501 board says so once");
  for (const claim of ["No results yet.", "No events yet.", "Agent details are unavailable.", "no role text"])
    assert(!servedPanel.includes(claim), `a 501 board claims nothing it cannot know: ${claim}`);
  assert(servedPanel.includes("Doing now") && servedPanel.includes("Queue"), "roster data still shows on a 501 board");
  const servedMain = servedHost.querySelector("main.agents-page")?.textContent ?? "";
  assert(!servedMain.includes("Some details aren’t available"), "a 501 is not reported as a failure");
  assert(!Array.from(servedHost.querySelectorAll("main.agents-page button")).some((b) => b.textContent?.trim() === "Retry"), "there is no Retry that can never succeed");
  for (const section of ["history", "instructions", "settings"] as const) {
    await mountServed("dev", section, liveRoster);
    const page = document.body.textContent ?? "";
    assert(!page.includes("Loading agent details"), `the ${section} section does not stick on loading on a 501 board`);
    assert(!page.includes("No events yet.") && !page.includes("No results yet."), `the ${section} section claims no empty history on a 501 board`);
  }
  // Only a known agent reads as "not recorded". Without a roster row nothing is
  // known, so a 501 claims nothing about its work, on any section.
  const unknownClaims = ["Nothing right now", "Nothing queued", "Nothing needs attention", "Loading agent details", "Loading provider", "No events yet.", "No results yet.", NOT_RECORDED];
  for (const [alias, roster, label] of [
    ["dev", failedRoster, "failed roster"],
    ["nobody", liveRoster, "unknown alias"],
  ] as const) {
    for (const section of ["settings", "history", "instructions"] as const) {
      await mountServed(alias, section, roster);
      const page = document.body.textContent ?? "";
      for (const claim of unknownClaims)
        assert(!page.includes(claim), `${label}, ${section}, 501: claims nothing it cannot know: ${claim}`);
      assert(page.includes("Some details aren’t available"), `${label}, ${section}, 501: reports that details are missing`);
    }
  }
  // A missing agent on 501 Overview shows one clean missing-agent notice without false empty claims.
  await mountServed("nobody", "overview", liveRoster);
  assert(!servedHost.querySelector("main.agents-page")?.textContent?.includes("no role text"), "an unread read claims no role text");
  assert(!servedHost.querySelector("main.agents-page")?.textContent?.includes("Some details"), "a missing agent on 501 has one clean answer");
  assert(servedHost.querySelector("main.agents-page")?.textContent?.includes("No agent named nobody"), "an unknown agent on a 501 board is reported as missing");
  // An ordinary failed read for an unlisted agent can still recover, so it keeps its Retry.
  detailNotServed = false;
  failDetail = true;
  await mountServed("dev", "overview", liveRoster); // A new page, so this read is its own.
  await mountServed("nobody", "overview", liveRoster);
  const failedUnlisted = servedHost.querySelector("main.agents-page")?.textContent ?? "";
  assert(failedUnlisted.includes("Some details aren’t available") && failedUnlisted.includes("Retry"), "a failed read for an unlisted agent keeps its line and Retry");
  failDetail = false;
  // A failed roster must not hide what a served read says about the agent.
  await mountServed("blocked", "overview", failedRoster);
  assert(servedHost.querySelector("main.agents-page")?.textContent?.includes("Recovery required"), "a failed roster keeps a fenced agent's recovery banner");
  detailNotServed = true;
  await mountServed("dev", "history", liveRoster);
  assert(servedHost.textContent?.includes(NOT_RECORDED), "a known agent's history says it isn't recorded");
  assert(!servedHost.querySelector(".rc-cats"), "no filters over a history the board doesn't keep");
  await mountServed("dev", "settings", liveRoster, true, true);
  assert(
    !servedHost.querySelector("button[aria-label='Agent settings']") &&
      !document.querySelector("[data-drawer='agent-settings']"),
    "hosted boards omit the dead Agent settings gear and drawer",
  );
  await mountServed("dev", "settings", liveRoster, true, false);
  assert(document.querySelector("[data-drawer='agent-settings']")?.textContent?.includes("doesn’t report runtime details"), "the runtime section says what is actually missing");
  assert(!servedHost.querySelector("main.agents-page button:disabled"), "nothing on the page is a disabled promise");
  // A 501 for another reason, such as an outdated daemon, is an ordinary failure.
  detailNotServedCode = "unsupported_daemon";
  await mountServed("dev", "history", liveRoster);
  assert(!servedHost.textContent?.includes(NOT_RECORDED), "another 501 does not claim the board keeps no history");
  assert(servedHost.textContent?.includes("Some details aren’t available") && servedHost.textContent?.includes("Retry"), "another 501 keeps its Retry");
  detailNotServedCode = "not_implemented";
  await mountServed("nobody", "overview", liveRoster);
  assert(servedHost.querySelector("main.agents-page")?.textContent?.includes("No agent named nobody"), "an unknown agent on a 501 board is still reported as missing");
  // A read still running says nothing about the agent, on a deep link.
  const unsettled = ["No events yet.", "No results yet.", "no role text"];
  holdDetail = true;
  await mountServed("dev", "overview", liveRoster);
  const inFlightPanel = servedHost.querySelector("#ap-panel")?.textContent ?? "";
  assert(inFlightPanel.includes("Doing now"), "Overview shows Work while the read runs");
  for (const claim of unsettled)
    assert(!inFlightPanel.includes(claim), `work, read in flight: claims nothing yet: ${claim}`);
  await React.act(async () => releaseDetail?.());
  await flush();
  holdDetail = false;
  await mountServed("dev", "history", liveRoster); // A new page, so its panel starts closed.
  await mountServed("dev", "overview", { ...liveRoster, data: null, status: "loading" });
  const pendingPanel = servedHost.querySelector("#ap-panel")?.textContent ?? "";
  assert(pendingPanel.includes("Doing now"), "Overview shows Work while the roster is pending");
  for (const claim of [...unsettled, "Nothing right now", "Nothing queued", "Nothing needs attention"])
    assert(!pendingPanel.includes(claim), `work, roster pending: claims nothing yet: ${claim}`);
  detailNotServed = false;
  const clickRetry = async (scope: Element | null) => {
    const retry = Array.from(scope?.querySelectorAll("button") ?? []).find((b) => b.textContent?.trim() === "Retry");
    assert(retry, "a failed read offers a Retry");
    await React.act(() => retry.click());
    await flush();
    await flush();
  };
  // CAD-2090 review: an unread role is neither "no skills" nor a dead end.
  const sellerRole = { id: "sales", title: "Sales", category: "ops", kind: "apps", instructions: "Sell", skills: ["pipeline"], tools: ["crm"], first_tasks: ["Call the first lead"] };
  rolesPayload = null;
  const seller = { id: "ap_3", alias: "Seller", role: "worker", team_role: "worker", catalogue: "sales", look: null, job: "Sell", model: "inherit", runtimes: [] };
  const withSeller = loaded({ daemon: "reachable", agents, totals: null, ...fresh, profiles: [seller] }) as unknown as typeof state;
  let openRoles = () => {};
  rolesGate = new Promise<void>((resolve) => {
    openRoles = resolve;
  });
  await mountServed("Seller", "skills", withSeller);
  const skillsPanel = () => servedHost.querySelector("#ap-panel")?.textContent ?? "";
  assert(skillsPanel().includes("Loading…") && !skillsPanel().includes("No skills are recorded"), "a role still being read claims no empty skills");
  openRoles();
  rolesGate = null;
  await flush();
  await flush();
  assert(skillsPanel().includes("couldn’t be read") && !skillsPanel().includes("No skills are recorded"), "a failed role read is not an empty list");
  rolesPayload = { roles: [sellerRole], categories: [], install: { hosted: true } };
  await clickRetry(servedHost.querySelector("#ap-panel"));
  assert(skillsPanel().includes("pipeline") && !skillsPanel().includes("couldn’t be read"), "Retry brings the role's skills back");
  // First-job chips open a composer in Channels, so they follow the same write rule.
  const runner = { ...seller, runtimes: ["stopped"] };
  const withRunner = loaded({ daemon: "reachable", agents, totals: null, ...fresh, profiles: [runner] }) as unknown as typeof state;
  const chipsFor = async (roster: typeof state, operator: boolean) => {
    await mountServed("stopped", "overview", roster, operator);
    return servedHost.querySelector("#ap-panel")?.textContent ?? "";
  };
  assert((await chipsFor(withRunner, true)).includes("Call the first lead"), "an operator on a live board gets first-job chips");
  assert(!(await chipsFor(withRunner, false)).includes("Call the first lead"), "a member gets no first-job chips");
  assert(!(await chipsFor({ ...withRunner, status: "stale", error: "Refresh unavailable" }, true)).includes("Call the first lead"), "a stale board offers no first-job chips");
  rolesPayload = null;
  // A failed read inside the gear drawer recovers there: the page's Retry is behind its scrim.
  const gearDrawer = () => document.querySelector("[data-drawer='agent-settings']");
  await mountServed("dev", "settings", liveRoster, true, false);
  assert(gearDrawer()?.textContent?.includes("Access unavailable"), "a failed access read says so");
  accessPayload = { grants: [], connections: [], custody: null };
  await clickRetry(gearDrawer());
  assert(gearDrawer()?.textContent?.includes("holds no connection grants"), "Retry re-reads connection access");
  failDetail = true;
  await mountServed("stopped", "settings", liveRoster, true, false);
  assert(!gearDrawer()?.textContent?.includes("No callable capability"), "a failed detail read is not an empty capability list");
  failDetail = false;
  await clickRetry(gearDrawer());
  assert(gearDrawer()?.textContent?.includes("session-stopped"), "Retry in the drawer re-reads the agent's details");
  accessPayload = null;
  await React.act(() => servedRoot.unmount());
  console.log("agents view checks passed");
}
main().catch(async (error) => {
  await React.act(() => root.unmount());
  throw error;
});
export {};
