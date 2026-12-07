/**
 * CAD-3091: Revamp agent Instructions and Routines UX with A2UI guided setup CTA.
 * Covers:
 * - Hosted Settings gear & drawer hidden on AgentPage
 * - Calm Company Master hero (title, scope pill, inline Running indicator, subtitle)
 * - InstructionsEditor .ap-doc-surface card, status dot, live char count, placeholder, empty-state guided setup CTA, and Refine in chat
 * - Guided setup wiring for Company Master ("home" -> "/") and MyAssistantPage ("member-assist:<scope>" -> "/?chat=assistant")
 * - RoutinesTab hosted subtitle, Guardrails optional fields + chips, and Daily Morning Brief card + 404/501 fail-closed hiding
 */
import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type { Agent, HiredProfile, Routine } from "../src/lib/types";
import type { TabContext } from "../src/features/agents/AgentTabs";
import type AgentPageType from "../src/features/agents/AgentPage";
import type MyAssistantPageType from "../src/features/agents/MyAssistantPage";
import type InstructionsEditorType from "../src/features/agents/InstructionsEditor";
import type RoutinesTabType from "../src/features/agents/RoutinesTab";
import type * as HookModule from "../src/features/agents/useInstructionsDoc";
import type { OwnDeps } from "../src/features/agents/instructionsDoc";

declare function require(name: string): unknown;
declare const process: { exitCode?: number };
export {};

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(`agentInstructionsRoutinesUx: ${why}`);
}

type ModuleLoader = { prototype: { require: (this: unknown, id: string) => unknown } };

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "http://localhost/agents/master?tab=instructions" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLSelectElement",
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
    "sessionStorage",
    "localStorage",
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"] as const) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module") as ModuleLoader;
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, [id]);
  };

  const React = require("react") as typeof ReactNs;
  const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
  const AgentPage = (require("../src/features/agents/AgentPage") as { default: typeof AgentPageType }).default;
  const MyAssistantPage = (require("../src/features/agents/MyAssistantPage") as { default: typeof MyAssistantPageType }).default;
  const InstructionsEditor = (require("../src/features/agents/InstructionsEditor") as { default: typeof InstructionsEditorType }).default;
  const RoutinesTab = (require("../src/features/agents/RoutinesTab") as { default: typeof RoutinesTabType }).default;
  const { useInstructionsDoc } = require("../src/features/agents/useInstructionsDoc") as typeof HookModule;
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
  const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const {
    composerDraftState,
    onComposerFocusRequest,
    setComposerDraft,
  } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  const { memberScope } = require("../src/features/home/memberThread") as typeof import("../src/features/home/memberThread");
  const { api } = require("../src/lib/api") as typeof import("../src/lib/api");

  allowPrivateReads();

  let workspaceInstructions = "";
  let personalInstructions = "Always answer concisely.";
  let morningBriefStatus = 200;
  let morningBriefState = {
    enabled: true,
    time: "09:00",
    days: "weekdays" as "weekdays" | "daily",
    timezone: "Asia/Hong_Kong",
    is_default: true,
    next_due_at: 1700000000000,
    last_sent_date: null as string | null,
  };
  let routineCreateCalls: Record<string, unknown>[] = [];
  let morningBriefSetCalls: Record<string, unknown>[] = [];
  const storedRoutines: Routine[] = [
    {
      id: "rt_1",
      name: "Morning triage",
      agent_alias: "master",
      trigger_kind: "schedule",
      cron: "0 9 * * 1-5",
      interval_mins: null,
      timezone: "Asia/Hong_Kong",
      active_hours: { start: "09:00", end: "18:00" },
      idle_only: true,
      max_runs_per_day: 2,
      max_runs: 20,
      event_source: null,
      target_kind: "markdown",
      markdown_path: "wiki:global/playbooks/triage.md",
      approved_rev: "1",
      current_rev: "1",
      script_path: null,
      approved_sha256: null,
      current_sha256: null,
      approval_drift: false,
      destination_thread: null,
      connection_account: null,
      checklist: [],
      inputs: {},
      status: "on",
      stored_status: "on",
      pause_reason: null,
      consecutive_failures: 0,
      next_due_at: null,
      last_run_at: null,
      last_run_state: null,
      created: 1,
      updated: 1,
    },
  ];

  const json = (body: unknown, status = 200) =>
    new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

  (globalThis as unknown as { fetch: typeof fetch }).fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const raw = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const url = new URL(raw, "http://localhost");
    const method = (init?.method ?? "GET").toUpperCase();
    const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};

    if (url.pathname === "/api/roles") return json({ roles: [], categories: [], install: { hosted: true } });
    if (url.pathname === "/api/master/instructions") {
      return json({ instructions: workspaceInstructions, revision: "1" });
    }
    if (url.pathname === "/api/member-assistant/instructions") {
      return json({ instructions: personalInstructions, revision: 3 });
    }
    if (url.pathname === "/api/member-assistant/state") {
      return json({
        assistant: {
          assistant_id: "assistant_personal_1",
          name: "Nova",
          look: "robot",
          tone: "Concise & direct",
          revision: 3,
        },
      });
    }
    if (url.pathname === "/api/member-assistant/morning-brief-get") {
      if (morningBriefStatus !== 200) return json({ error: "unavailable" }, morningBriefStatus);
      return json({ brief: morningBriefState });
    }
    if (url.pathname === "/api/member-assistant/morning-brief-set") {
      morningBriefSetCalls.push(body);
      morningBriefState = {
        ...morningBriefState,
        ...(typeof body.enabled === "boolean" ? { enabled: body.enabled } : {}),
        ...(typeof body.time === "string" ? { time: body.time } : {}),
        ...(body.days === "weekdays" || body.days === "daily" ? { days: body.days } : {}),
        is_default: false,
      };
      return json({ brief: morningBriefState });
    }
    if (url.pathname === "/api/routines" && method === "GET") {
      return json({ routines: storedRoutines, staged_proposals: [], waiting_runs: [] });
    }
    if (url.pathname === "/api/routines" && method === "POST") {
      routineCreateCalls.push(body);
      const created: Routine = {
        ...storedRoutines[0]!,
        id: `rt_${storedRoutines.length + 1}`,
        name: String(body.name ?? "Created"),
        trigger_kind: body.trigger_kind === "event" ? "event" : "schedule",
        active_hours: body.active_hours as { start: string; end: string } | undefined,
        idle_only: body.idle_only === true ? true : undefined,
        max_runs_per_day: typeof body.max_runs_per_day === "number" ? body.max_runs_per_day : undefined,
        max_runs: typeof body.max_runs === "number" ? body.max_runs : undefined,
        status: "waiting_approval",
      };
      storedRoutines.push(created);
      return json({ ok: true, routine: created });
    }
    if (url.pathname.startsWith("/api/routines/")) {
      const id = url.pathname.split("/").pop()!;
      const found = storedRoutines.find((r) => r.id === id) ?? storedRoutines[0]!;
      return json({ routine: found });
    }
    if (url.pathname === "/api/endpoints") return json({ endpoints: [] });
    if (url.pathname === "/api/connections") return json({ connections: [] });
    if (url.pathname === "/api/agents/master") {
      return json({ agent: { alias: "master", provider: "pi", endpoint_kind: "pty" }, queued: 0, unknown: 0, running: [{ id: "t1" }], events: [], fenced: false, on: [] });
    }
    if (url.pathname === "/api/agents/dev") {
      return json({ agent: { alias: "dev", provider: "pi", endpoint_kind: "pty", instructions: "Build things." }, queued: 0, unknown: 0, running: [], events: [], fenced: false, on: [] });
    }
    if (url.pathname === "/api/timezone") return json({ company: "Asia/Hong_Kong", viewer: "Asia/Hong_Kong" });
    return json({ error: "not_found" }, 404);
  }) as typeof fetch;

  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const flush = async () => {
    await React.act(async () => {
      await new Promise((r) => setTimeout(r, 25));
    });
  };
  const findBtn = (label: string) =>
    Array.from(host.querySelectorAll("button")).find((b) => b.textContent?.trim() === label) as HTMLButtonElement | undefined;
  const setInput = async (el: HTMLInputElement | HTMLTextAreaElement, val: string) => {
    const proto = el instanceof HTMLTextAreaElement ? win.HTMLTextAreaElement.prototype : win.HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(proto, "value")!.set!;
    await React.act(async () => {
      setter.call(el, val);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };
  const clickEl = async (el: Element | null | undefined) => {
    assert(el, "expected clickable element");
    await React.act(async () => {
      el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    await flush();
  };

  // 1. Hosted Company Master hero + hidden Settings gear + empty-state Guided setup CTA
  const masterObserved: Agent = {
    alias: "master",
    provider: "pi",
    endpoint_kind: "pty",
    role: "Master",
    state: "busy",
    group: "pm",
    group_root: false,
    tasks: [],
    running: 1,
    queued: 0,
    unknown: 0,
    parked: 0,
    fenced: false,
    on: [],
  };
  const focusEvents: string[] = [];
  const offFocus = onComposerFocusRequest((k) => focusEvents.push(k));

  const renderAgentPage = async (hostedBoard: boolean, alias: string, observed: Agent, companyMaster: boolean) => {
    await React.act(async () => {
      root.render(
        React.createElement(NavigationProvider, {
          adapter: hostNavigation,
          children: React.createElement(
            LocaleProvider,
            null,
            React.createElement(AgentPage, {
              alias,
              observed,
              roles: { data: null, error: null, retry: () => {} },
              profiles: [] as HiredProfile[],
              tab: "settings",
              onTab: () => {},
              onBack: () => {},
              onOpenIssue: () => {},
              hosted: hostedBoard,
              groups: [],
              rosterLoaded: true,
              rosterFailed: false,
              rosterStale: false,
              onRetryRoster: () => {},
              operator: true,
              onRetryAccess: () => {},
              hostedBoard,
              companyMaster,
              hiredWork: null,
              onToast: () => {},
            }),
          ),
        }),
      );
    });
    await flush();
  };

  await renderAgentPage(true, "master", masterObserved, true);
  assert(host.querySelector("button[aria-label='Agent settings']") === null, "hosted board omits Settings gear button");
  assert(document.querySelector("[data-drawer='agent-settings']") === null, "hosted board ignores tab=settings and hides Settings drawer");
  assert(host.querySelector(".ap-hero h1")?.textContent === "Company Master", "hosted Company Master shows calm title");
  assert(host.querySelector(".ap-hero")?.textContent?.includes("Company · Owners only"), "hosted Company Master shows neutral scope pill");
  assert(host.querySelector(".ap-running-pill")?.textContent?.includes("Running"), "hosted Company Master shows inline Running indicator when active");
  assert(
    host.querySelector(".ap-sub")?.textContent?.includes("Shared company rules, tone, and approval guardrails for your workspace."),
    "hosted Company Master shows calm subtitle",
  );
  assert(host.querySelector(".ap-doc-surface") !== null, "InstructionsEditor renders .ap-doc-surface card");
  assert(host.querySelector(".ap-doc-status")?.textContent?.includes("Saved"), "status dot shows Saved when clean");
  assert(host.querySelector(".ap-doc-count")?.textContent?.includes("0 chars"), "live char count shows 0 chars");
  assert(
    host.querySelector("textarea.ap-doc-text")?.getAttribute("placeholder")?.includes("Shared rules") ||
      host.querySelector("textarea.ap-doc-text")?.getAttribute("placeholder")?.includes("shared rules"),
    "Company Master textarea has helpful placeholder",
  );
  assert(
    host.textContent?.includes("Prefer a quick checklist instead of writing Markdown from scratch?"),
    "empty instructions surface shows guided setup prompt",
  );
  assert(findBtn("Guided setup") !== undefined, "header shows Guided setup when empty");
  assert(!host.textContent?.includes("Scheduled routines") && !host.textContent?.includes("Knowledge"), "no Knowledge or Scheduled routines strip on Instructions");

  setComposerDraft("home", "");
  await clickEl(findBtn("Start guided setup →"));
  assert(location.pathname === "/", "Company Master guided setup navigates to /");
  assert(composerDraftState("home").text.includes("Company Master"), "Company Master guided setup populates 'home' composer draft");
  assert(focusEvents.includes("home"), "Company Master guided setup requests focus on 'home'");

  // Non-hosted non-master agent keeps Settings gear
  await renderAgentPage(false, "dev", { ...masterObserved, alias: "dev", running: 0, state: "idle" }, false);
  assert(host.querySelector("button[aria-label='Agent settings']") !== null, "native board keeps Settings gear button");
  assert(document.querySelector("[data-drawer='agent-settings']") !== null, "native board keeps Settings drawer for tab=settings");

  // 2. InstructionsEditor Refine in chat + states
  let editorPhase: "idle" | "unconfirmed" = "idle";
  const editorOwnDeps: OwnDeps = {
    read: async () => ({ text: "Initial rules", revision: "1" }),
    write: async (_k, _b, text) => {
      if (editorPhase === "unconfirmed") throw new TypeError("offline");
      return { text, revision: "2" };
    },
  };
  let guidedClicks = 0;
  function EditorHarness() {
    const doc = useInstructionsDoc({
      alias: "master",
      kind: "workspace",
      profileId: null,
      nativeServed: null,
      writable: true,
      onSaved: () => undefined,
      toast: () => undefined,
      ownDeps: editorOwnDeps,
    });
    if (doc.read !== "ready") return React.createElement("p", null, "loading");
    return React.createElement(InstructionsEditor, {
      doc,
      writable: true,
      resetTo: null,
      placeholder: "Write rules…",
      onGuidedSetup: () => {
        guidedClicks += 1;
      },
      contextHeading: "Loaded",
      contextLines: [],
      contextNote: null,
    });
  }
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(EditorHarness)));
  });
  await flush();
  assert(findBtn("Refine in chat") !== undefined, "non-empty editable editor shows Refine in chat");
  assert(findBtn("Start guided setup →") === undefined, "non-empty editor hides empty-state checklist prompt");
  assert(host.querySelector(".ap-doc-count")?.textContent === "13 chars", "live char count matches text length");
  await clickEl(findBtn("Refine in chat"));
  assert(guidedClicks === 1, "clicking Refine in chat invokes onGuidedSetup");

  const area = host.querySelector("textarea.ap-doc-text") as HTMLTextAreaElement;
  await setInput(area, "Updated rules text");
  assert(host.querySelector(".ap-doc-status")?.textContent === "Unsaved changes", "status dot updates to Unsaved changes");
  assert(host.querySelector(".ap-doc-count")?.textContent === "18 chars", "char count updates live");
  editorPhase = "unconfirmed";
  await clickEl(findBtn("Save"));
  assert(host.querySelector(".ap-doc-status")?.textContent === "Unconfirmed", "status dot shows Unconfirmed on dropped save");

  // 3. MyAssistantPage guided setup wires exact member-assist:<scope> key and navigates to /?chat=assistant
  win.history.replaceState({}, "", "/agents/assistant");
  focusEvents.length = 0;
  const sessionId = "sess_abc";
  const viewerSub = "user_123";
  const expectedMemberKey = `member-assist:${memberScope(sessionId, viewerSub)}`;
  setComposerDraft(expectedMemberKey, "");
  await React.act(async () => {
    root.render(
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(
          LocaleProvider,
          null,
          React.createElement(MyAssistantPage, {
            row: { scope: "personal", opens: "home", name: "Nova", look: "robot", bootstrap_state: "complete", conversation_id: "c1" },
            tab: "instructions",
            operator: false,
            hostedBoard: true,
            scopedRoster: true,
            viewerSub,
            sessionId,
            onBack: () => {},
            onToast: () => {},
          }),
        ),
      }),
    );
  });
  await flush();
  assert(
    host.querySelector("textarea.ap-doc-text")?.getAttribute("placeholder")?.includes("Tell your assistant how you work"),
    "MyAssistantPage passes personal assistant placeholder",
  );
  await clickEl(findBtn("Refine in chat"));
  assert(`${location.pathname}${location.search}` === "/?chat=assistant", "MyAssistantPage guided setup navigates to /?chat=assistant");
  assert(composerDraftState(expectedMemberKey).text.includes("personal assistant"), "MyAssistantPage sets member-assist:<scope> composer draft");
  assert(focusEvents.includes(expectedMemberKey), "MyAssistantPage requests focus for exact member-assist:<scope> key");
  offFocus();

  // 4. RoutinesTab: hosted subtitle, Guardrails create + chips, and Daily Morning Brief
  const makeTabCtx = (over: Partial<TabContext> = {}): TabContext => ({
    alias: "assistant_personal_1",
    personalAssistant: true,
    displayName: "Nova",
    profile: undefined,
    observed: undefined,
    detail: null,
    role: null,
    hosted: true,
    hostedBoard: true,
    scopedRoster: true,
    resume: undefined,
    onOpenIssue: () => {},
    hired: undefined,
    operator: false,
    writable: true,
    readOnlyReason: null,
    toast: () => {},
    stats: [],
    detailFailed: false,
    detailNotServed: false,
    retryDetail: () => {},
    roleRead: "read",
    retryRole: () => {},
    doc: {
      kind: "personal",
      read: "ready",
      served: "",
      draft: null,
      phase: "idle",
      profile: null,
      working: null,
      applies: "next_turn",
      selection: { current: { start: 0, end: 0, top: 0 } },
      retry: () => {},
      setDraft: () => {},
      discard: () => {},
      save: () => {},
      saveMine: () => {},
      useTheirs: () => {},
      check: () => {},
      saveSkills: async () => ({ kind: "saved" }),
      saveEnabledTools: async () => ({ kind: "saved" }),
    },
    ...over,
  });

  await React.act(async () => {
    root.render(
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(
          LocaleProvider,
          null,
          React.createElement(RoutinesTab, { c: makeTabCtx() }),
        ),
      }),
    );
  });
  await flush();

  assert(
    host.textContent?.includes("Run approved playbooks on a schedule or when an event happens.") &&
      !host.querySelector(".rtn-head")?.textContent?.includes("SHA-256"),
    "RoutinesTab renders clean hosted subtitle without SHA-256 jargon",
  );
  // Guardrail chips on existing routine row
  const rowChips = Array.from(host.querySelectorAll(".rtn-guardrail-chip")).map((el) => el.textContent);
  assert(
    rowChips.includes("Active 09:00–18:00") &&
      rowChips.includes("Idle only") &&
      rowChips.includes("Max 2/day") &&
      rowChips.includes("Max 20 total"),
    "RoutinesTab displays concise mono guardrail chips on routine rows",
  );

  // Daily Morning Brief card
  const briefCard = host.querySelector("[data-morning-brief]");
  assert(briefCard !== null, "Daily Morning Brief card renders at top when personalAssistant=true");
  assert(briefCard.textContent?.includes("Asia/Hong_Kong"), "Morning Brief card displays timezone");
  const briefSwitch = briefCard.querySelector<HTMLButtonElement>("button[role='switch']");
  assert(briefSwitch?.getAttribute("aria-checked") === "true", "Morning Brief switch reflects initial enabled state");
  await clickEl(briefSwitch);
  const timeInput = briefCard.querySelector<HTMLInputElement>("#rtn-brief-time")!;
  await setInput(timeInput, "08:30");
  const everyDayBtn = Array.from(briefCard.querySelectorAll<HTMLButtonElement>("button[role='radio']")).find(
    (b) => b.textContent === "Every day",
  );
  await clickEl(everyDayBtn);
  const saveBriefBtn = Array.from(briefCard.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent === "Save",
  );
  await clickEl(saveBriefBtn);
  assert(
    morningBriefSetCalls.length === 1 &&
      morningBriefSetCalls[0]!.enabled === false &&
      morningBriefSetCalls[0]!.time === "08:30" &&
      morningBriefSetCalls[0]!.days === "daily",
    "Daily Morning Brief Save sends enabled, time, and days to /api/member-assistant/morning-brief-set",
  );

  // Guardrails in + New routine drawer
  await clickEl(findBtn("+ New routine"));
  const drawer = document.querySelector("[data-drawer='routine-new']")!;
  assert(drawer !== null, "+ New routine drawer opens");
  const guardrailsDetails = drawer.querySelector<HTMLDetailsElement>("details.rtn-guardrails")!;
  assert(guardrailsDetails !== null, "Guardrails (optional) collapsible details present");
  guardrailsDetails.open = true;
  await setInput(drawer.querySelector<HTMLInputElement>("#rtn-name")!, "Guarded check");
  const checkboxes = Array.from(guardrailsDetails.querySelectorAll<HTMLInputElement>("input[type='checkbox']"));
  assert(checkboxes.length === 2, "active hours and idle_only checkboxes render for scheduled routine");
  await clickEl(checkboxes[0]!); // Limit to active hours
  await setInput(drawer.querySelector<HTMLInputElement>("#rtn-active-start")!, "08:00");
  await setInput(drawer.querySelector<HTMLInputElement>("#rtn-active-end")!, "17:00");
  await clickEl(checkboxes[1]!); // Idle only
  await setInput(drawer.querySelector<HTMLInputElement>("#rtn-max-per-day")!, "3");
  await setInput(drawer.querySelector<HTMLInputElement>("#rtn-max-runs")!, "15");
  const createBtn = Array.from(drawer.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent === "Create routine",
  );
  await clickEl(createBtn);
  assert(
    routineCreateCalls.length === 1 &&
      JSON.stringify(routineCreateCalls[0]!.active_hours) === JSON.stringify({ start: "08:00", end: "17:00" }) &&
      routineCreateCalls[0]!.idle_only === true &&
      routineCreateCalls[0]!.max_runs_per_day === 3 &&
      routineCreateCalls[0]!.max_runs === 15,
    "creating routine sends populated guardrail fields cleanly",
  );

  // Close opened detail drawer and test 404 / 501 fail-closed quiet hiding of Morning Brief
  for (const status of [404, 501]) {
    morningBriefStatus = status;
    await React.act(async () => {
      root.render(
        React.createElement(NavigationProvider, {
          adapter: hostNavigation,
          children: React.createElement(
            LocaleProvider,
            null,
            React.createElement(RoutinesTab, { key: `brief-${status}`, c: makeTabCtx() }),
          ),
        }),
      );
    });
    await flush();
    assert(
      host.querySelector("[data-morning-brief]") === null && !host.textContent?.includes("Daily Morning Brief"),
      `Morning Brief hides quietly on ${status}`,
    );
  }

  // Silence unused api import warning if any
  assert(typeof api.memberAssistMorningBriefGet === "function", "api exposes memberAssistMorningBriefGet");
  resetPrivateSession();
  await React.act(async () => {
    root.unmount();
  });
  console.log("agentInstructionsRoutinesUx checks passed");
}

main().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
