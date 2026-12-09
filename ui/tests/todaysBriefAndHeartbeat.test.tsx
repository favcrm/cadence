import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type { Overview, Routine, RoutineRun } from "../src/lib/types";
import type { TabContext } from "../src/features/agents/AgentTabs";
import type RoutinesTabType from "../src/features/agents/RoutinesTab";
import type HomeType from "../src/features/home/Home";

declare function require(name: string): unknown;
declare const process: { cwd(): string; exitCode?: number };
export {};

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(`todaysBriefAndHeartbeat: ${why}`);
}

type ModuleLoader = { prototype: { require: (this: unknown, id: string) => unknown } };

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "http://localhost/agents/master?tab=routines" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLSelectElement",
    "HTMLTextAreaElement",
    "HTMLButtonElement",
    "SVGElement",
    "EventTarget",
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
  for (const name of [
    "addEventListener",
    "removeEventListener",
    "requestAnimationFrame",
    "cancelAnimationFrame",
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "crypto", { value: (require("crypto") as { webcrypto: unknown }).webcrypto, configurable: true });
  Object.defineProperty(globalThis, "matchMedia", {
    value: () => ({
      matches: false,
      media: "",
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }),
    configurable: true,
    writable: true,
  });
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
  const { LocaleProvider, translateUiText } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
  const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const RoutinesTab = (require("../src/features/agents/RoutinesTab") as { default: typeof RoutinesTabType }).default;
  const Home = (require("../src/features/home/Home") as { default: typeof HomeType }).default;
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const { streamFixture } = require("./streamFixture") as typeof import("./streamFixture");

  allowPrivateReads();

  const nowSec = Math.floor(Date.now() / 1000);
  const sampleRoutines: Routine[] = [
    {
      id: "rt_hb",
      name: "Inbox Heartbeat",
      agent_alias: "scout",
      trigger_kind: "schedule",
      cron: null,
      interval_mins: 30,
      timezone: "Asia/Hong_Kong",
      active_hours: { start: "09:00", end: "18:00" },
      idle_only: true,
      event_source: null,
      target_kind: "markdown",
      markdown_path: "wiki:global/playbooks/heartbeat.md",
      approved_rev: "1",
      current_rev: "1",
      script_path: null,
      approved_sha256: null,
      current_sha256: null,
      approval_drift: false,
      destination_thread: null,
      connection_account: null,
      checklist: [],
      inputs: { preset: "heartbeat", notify_mode: "changes_only" },
      status: "on",
      stored_status: "on",
      pause_reason: null,
      consecutive_failures: 0,
      next_due_at: nowSec + 1800,
      last_run_at: nowSec - 120,
      last_run_state: "skipped_empty",
      created: nowSec - 86400,
      updated: nowSec - 120,
    },
    {
      id: "rt_done",
      name: "Daily Triage",
      agent_alias: "master",
      trigger_kind: "schedule",
      cron: "0 9 * * 1-5",
      interval_mins: null,
      timezone: "Asia/Hong_Kong",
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
      next_due_at: nowSec + 3600,
      last_run_at: nowSec - 300,
      last_run_state: "completed",
      created: nowSec - 86400,
      updated: nowSec - 300,
    },
    {
      id: "rt_old",
      name: "Stale Check",
      agent_alias: "master",
      trigger_kind: "schedule",
      cron: "0 9 * * 1",
      interval_mins: null,
      timezone: "Asia/Hong_Kong",
      event_source: null,
      target_kind: "markdown",
      markdown_path: "wiki:global/playbooks/stale.md",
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
      next_due_at: nowSec + 3600,
      last_run_at: nowSec - 90_000,
      last_run_state: "completed",
      created: nowSec - 172_800,
      updated: nowSec - 90_000,
    },
  ];

  const sampleRuns: RoutineRun[] = [
    {
      id: "run_empty",
      routine_id: "rt_hb",
      due_instant: nowSec - 600,
      trigger_source: "schedule",
      state: "skipped_empty",
      skip_reason: "no_changes",
      approved_rev: "1",
      approved_sha256: null,
      checklist_state: [],
      script_output: { delta_hash: "abc123" },
      message_id: null,
      error: null,
      started_at: nowSec - 600,
      finished_at: nowSec - 600,
    },
    {
      id: "run_quiet",
      routine_id: "rt_hb",
      due_instant: nowSec - 1200,
      trigger_source: "schedule",
      state: "skipped_quiet_hours",
      approved_rev: "1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: null,
      error: null,
      started_at: nowSec - 1200,
      finished_at: nowSec - 1200,
    },
    {
      id: "run_busy",
      routine_id: "rt_hb",
      due_instant: nowSec - 1800,
      trigger_source: "schedule",
      state: "skipped_busy",
      approved_rev: "1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: null,
      error: null,
      started_at: nowSec - 1800,
      finished_at: nowSec - 1800,
    },
    {
      id: "run_cap",
      routine_id: "rt_hb",
      due_instant: nowSec - 2400,
      trigger_source: "schedule",
      state: "skipped_daily_cap",
      approved_rev: "1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: null,
      error: null,
      started_at: nowSec - 2400,
      finished_at: nowSec - 2400,
    },
  ];

  const sampleWaitingRuns: RoutineRun[] = [
    {
      id: "run_wait_1",
      routine_id: "rt_done",
      due_instant: nowSec - 120,
      trigger_source: "schedule",
      state: "waiting_approval",
      approved_rev: "1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: null,
      error: null,
      started_at: nowSec - 120,
      finished_at: null,
      routine_name: "Daily Triage",
      agent_alias: "master",
    },
  ];

  // 1. Mock fetch for both Home and RoutinesTab behavioral checks
  const routineCreateCalls: Record<string, unknown>[] = [];
  const storedRoutines: Routine[] = [...sampleRoutines];
  const masterPayload = {
    alias: "master",
    identity: { name: null, tone: null, look: "robot", revision: "fixture" },
    provider: "fixture",
    endpoint_kind: "fixture",
    live: true,
    turn: null,
    queue: [],
  };
  const json = (body: unknown, status = 200) =>
    new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

  (globalThis as unknown as { fetch: typeof fetch }).fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const raw = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const url = new URL(raw, "http://localhost");
    const method = (init?.method ?? "GET").toUpperCase();
    const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};

    if (url.pathname.endsWith("/stream")) {
      return streamFixture(url.href, masterPayload as never, init?.signal);
    }
    if (url.pathname === "/api/threads/master") {
      return json({ thread: { id: "home-thread", alias: "master" }, entries: [], more_before: false });
    }
    if (url.pathname === "/api/master/state") return json(masterPayload);
    if (url.pathname === "/api/agents") {
      return json({ daemon: "reachable", agents: [{ alias: "master", state: "running" }], profiles: [], totals: null });
    }
    if (url.pathname === "/api/meta") return json({ operator: true, read_only: false });
    if (url.pathname === "/api/routines" && method === "GET") {
      return json({ routines: storedRoutines, staged_proposals: [], waiting_runs: sampleWaitingRuns });
    }
    if (url.pathname === "/api/routines" && method === "POST") {
      routineCreateCalls.push(body);
      const created: Routine = {
        ...sampleRoutines[0]!,
        id: "rt_created",
        name: String(body.name ?? "Created"),
        interval_mins: typeof body.interval_mins === "number" ? body.interval_mins : null,
        cron: typeof body.cron === "string" ? body.cron : null,
        timezone: typeof body.timezone === "string" ? body.timezone : "Asia/Hong_Kong",
        active_hours: body.active_hours as { start: string; end: string } | undefined,
        idle_only: body.idle_only === true,
        inputs: (body.inputs as Record<string, unknown> | undefined) ?? {},
        status: "waiting_approval",
      };
      storedRoutines.push(created);
      return json({ ok: true, routine: created });
    }
    if (url.pathname === "/api/routines/rt_hb") {
      return json({
        routine: {
          ...sampleRoutines[0],
          runs: sampleRuns,
        },
        checkpoints: [],
      });
    }
    if (url.pathname === "/api/agent/connections" || url.pathname === "/api/connections") {
      return json({ connections: [] });
    }
    return json({});
  }) as typeof fetch;

  const flush = async () => {
    for (let i = 0; i < 6; i++) {
      await React.act(async () => {
        await new Promise((r) => setTimeout(r, 0));
      });
    }
  };
  const clickEl = async (el: Element | null | undefined) => {
    assert(el, "expected element to click");
    await React.act(async () => {
      el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    await flush();
  };
  const setInput = async (el: HTMLInputElement | HTMLSelectElement, val: string) => {
    await React.act(async () => {
      const proto = el.tagName === "SELECT" ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, "value");
      desc?.set?.call(el, val);
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await flush();
  };

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  // 2. Behavioral Home render check: populated routine_needs & routine_step_holds render no static Today's Brief bar
  const populatedOverview: Overview = {
    needs_me: [
      {
        kind: "decision",
        id: "dec-1",
        title: "Pending decision",
        why: "Requires review",
        age: "1m",
        project: "demo",
        command: "review",
      } as unknown as Overview["needs_me"][number],
    ],
    drift: { dirty: [], ahead: [], behind: [], untracked: [] } as unknown as Overview["drift"],
    projects: [],
    github: { state: "ok" },
    daemon: { reachable: true },
    routine_needs: sampleRoutines,
    routine_step_holds: sampleWaitingRuns,
    generated_at: nowSec,
  };
  await React.act(async () => {
    resources.agents.write(() => ({
      daemon: "reachable",
      agents: [{ alias: "master", state: "running" }],
      profiles: [],
      totals: null,
    }) as never);
    resources.overview.write(() => populatedOverview);
  });
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(
          NavigationProvider,
          { adapter: hostNavigation, children: React.createElement(Home, {
            readOnly: false,
            hosted: true,
            overview: resources.overview.get(),
            onOpenIssue: () => undefined,
            onOpenDecision: () => undefined,
            permissionsHref: "/settings/permissions",
            resolveAppPath: () => null,
            workspaceEmpty: false,
          }) },
        ),
      ),
    );
  });
  await flush();
  assert(host.querySelector("[data-todays-brief-card]") === null, "Home renders no [data-todays-brief-card] even when routines hold waiting runs");
  assert(!(host.textContent ?? "").includes("Today's Brief"), "Home renders no static Today's Brief copy");

  // 3. RoutinesTab Silent Heartbeat preset + Recent runs zero-token skip messages
  const tabCtx: TabContext = {
    alias: "scout",
    personalAssistant: false,
    displayName: "Scout",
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
    operator: true,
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
      kind: "workspace",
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
  };

  await React.act(async () => {
    root.render(
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(
          LocaleProvider,
          null,
          React.createElement(RoutinesTab, { c: tabCtx }),
        ),
      }),
    );
  });
  await flush();

  assert(
    host.textContent?.includes("Silent Heartbeat · Every 30m (Asia/Hong_Kong · 09:00-18:00)"),
    "scheduleSummary formats existing Silent Heartbeat routine",
  );

  // Open Inbox Heartbeat detail and switch to Recent runs tab to verify 0 LLM tokens used labels
  const inboxBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
    b.textContent?.includes("Inbox Heartbeat"),
  );
  await clickEl(inboxBtn);
  const runsTabBtn = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.trim() === "Recent runs",
  );
  await clickEl(runsTabBtn);
  const runsText = document.body.textContent ?? "";
  for (const expected of [
    "Skipped (no changes) — 0 LLM tokens used",
    "Skipped (quiet hours) — 0 LLM tokens used",
    "Skipped (agent busy) — 0 LLM tokens used",
    "Skipped (daily cap) — 0 LLM tokens used",
  ]) {
    assert(runsText.includes(expected), `missing run label: ${expected}`);
  }

  // Open New routine drawer -> Silent Heartbeat preset -> submit
  const newBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
    b.textContent?.includes("New routine"),
  );
  await clickEl(newBtn);

  const drawer = document.querySelector("[data-drawer='routine-new']");
  assert(drawer !== null, "+ New routine drawer opens");
  const hbPresetBtn = Array.from(drawer.querySelectorAll<HTMLButtonElement>("button.rtn-preset")).find((b) =>
    b.textContent?.includes("Silent Heartbeat"),
  );
  await clickEl(hbPresetBtn);
  assert(hbPresetBtn?.getAttribute("aria-pressed") === "true", "Silent Heartbeat preset active");
  const hbPanel = drawer.querySelector("[data-heartbeat-panel]");
  assert(hbPanel !== null, "Silent Heartbeat options panel renders");
  const tzInputBefore = drawer.querySelector<HTMLInputElement>("#rtn-tz");
  assert(tzInputBefore?.value === "UTC", `expected companyZone UTC preserved, got ${tzInputBefore?.value}`);
  assert(hbPanel.textContent?.includes("Working hours (UTC)"), "heartbeat label reflects active company timezone");

  const hkTzBtn = Array.from(drawer.querySelectorAll<HTMLButtonElement>("button.rtn-preset")).find(
    (b) => b.textContent?.trim() === "Asia/Hong_Kong",
  );
  await clickEl(hkTzBtn);
  assert(hbPanel.textContent?.includes("Working hours (Asia/Hong_Kong)"), "heartbeat label updates dynamically on timezone change");

  const nameInput = drawer.querySelector<HTMLInputElement>("#rtn-name")!;
  await setInput(nameInput, "Watcher Heartbeat");

  const btn15 = Array.from(hbPanel.querySelectorAll<HTMLButtonElement>("button.rtn-preset")).find(
    (b) => b.textContent?.trim() === "15m",
  );
  await clickEl(btn15);

  const notifySelect = hbPanel.querySelector<HTMLSelectElement>("#rtn-hb-notify")!;
  await setInput(notifySelect, "escalations_only");

  const createBtn = Array.from(drawer.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
    b.textContent?.includes("Create routine"),
  );
  await clickEl(createBtn);

  assert(routineCreateCalls.length === 1, `expected 1 create call, got ${routineCreateCalls.length}`);
  const sent = routineCreateCalls[0]!;
  assert(sent.interval_mins === 15, `expected interval_mins=15, got ${String(sent.interval_mins)}`);
  assert(sent.timezone === "Asia/Hong_Kong", `expected Asia/Hong_Kong timezone, got ${String(sent.timezone)}`);
  assert(sent.idle_only === true, "expected idle_only=true for Silent Heartbeat");
  const activeHours = sent.active_hours as { start: string; end: string } | undefined;
  assert(
    activeHours?.start === "09:00" && activeHours?.end === "18:00",
    "expected default active_hours 09:00-18:00",
  );
  const inputs = sent.inputs as Record<string, unknown> | undefined;
  assert(
    inputs?.preset === "heartbeat" && inputs?.notify_mode === "escalations_only",
    "expected inputs.preset=heartbeat and inputs.notify_mode=escalations_only",
  );

  // 5. Traditional Chinese localization keys
  assert(translateUiText("Today's Brief", "zh-TW") === "今日簡報", "zh-TW Today's Brief translation");
  assert(translateUiText("Silent Heartbeat", "zh-TW") === "靜默心跳", "zh-TW Silent Heartbeat translation");
  assert(
    translateUiText("Skipped (no changes) — 0 LLM tokens used", "zh-TW") === "已跳過（無變更）— 0 LLM 代幣耗用",
    "zh-TW skipped no changes translation",
  );

  resetPrivateSession();
  root.unmount();
  host.remove();
  win.close();
  console.log("todaysBriefAndHeartbeat.test.tsx: ALL PASSED");
}

main().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
