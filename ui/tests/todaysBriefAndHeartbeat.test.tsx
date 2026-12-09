import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type { Routine, RoutineRun } from "../src/lib/types";
import type { TabContext } from "../src/features/agents/AgentTabs";
import type { StagedWrite } from "../src/features/decisions/stagedWrite";
import type RoutinesTabType from "../src/features/agents/RoutinesTab";
import type TodaysBriefCardType from "../src/features/home/TodaysBriefCard";

declare function require(name: string): unknown;
declare const process: { exitCode?: number };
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
  const { buildTodaysBrief } = require("../src/features/home/todaysBrief") as typeof import("../src/features/home/todaysBrief");
  const TodaysBriefCard = (require("../src/features/home/TodaysBriefCard") as { default: typeof TodaysBriefCardType }).default;
  const RoutinesTab = (require("../src/features/agents/RoutinesTab") as { default: typeof RoutinesTabType }).default;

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

  const sampleDecisions: StagedWrite[] = [
    {
      id: "act_1",
      kind: "connected_effect",
      status: "pending",
      createdAt: nowSec - 60,
      decidedAt: null,
      title: "Send weekly update email",
      app: "Gmail",
      target: null,
      changes: [],
      unchangedCount: 0,
      changesComplete: true,
      reason: null,
      consent: null,
      effects: [],
      raw: "{}",
      origin: { via: "chat", kind: "agent", label: "Agent", actor: "master" },
      proposer: null,
      result: null,
      recordLink: null,
      connected: null,
    },
  ];

  // 1. Pure buildTodaysBrief verification
  const summary = buildTodaysBrief({
    pendingDecisions: sampleDecisions,
    routines: sampleRoutines,
    waitingRuns: sampleWaitingRuns,
    nowSec,
  });
  assert(summary.waitingCount === 2, `expected 2 waiting items, got ${summary.waitingCount}`);
  assert(summary.finishedCount === 1 && summary.finishedItems[0]?.id === "rt_done", "finished excludes >24h stale routine");
  assert(summary.quietCount === 1 && summary.quietItems[0]?.id === "rt_hb", "quiet checks counts skipped_empty routine");
  assert(summary.hasActivity === true, "hasActivity should be true");

  const emptySummary = buildTodaysBrief({
    pendingDecisions: [],
    routines: [sampleRoutines[2]!],
    waitingRuns: [],
    nowSec,
  });
  assert(emptySummary.hasActivity === false, "hasActivity should be false when all counts 0");

  // 2. Mock fetch for TodaysBriefCard & RoutinesTab
  const routineCreateCalls: Record<string, unknown>[] = [];
  const routinesListCalls: string[] = [];
  const storedRoutines: Routine[] = [...sampleRoutines];
  const json = (body: unknown, status = 200) =>
    new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

  (globalThis as unknown as { fetch: typeof fetch }).fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const raw = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const url = new URL(raw, "http://localhost");
    const method = (init?.method ?? "GET").toUpperCase();
    const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};

    if (url.pathname === "/api/routines" && method === "GET") {
      routinesListCalls.push(url.pathname);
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

  // 3. TodaysBriefCard gating (canReadRoutines=false), render, expand, decision callback, dismiss
  let openedActionId: string | null = null;
  await React.act(async () => {
    root.render(
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(
          LocaleProvider,
          null,
          React.createElement(TodaysBriefCard, {
            hosted: true,
            canReadRoutines: false,
            pendingDecisions: sampleDecisions,
            onOpenDecision: (id: string) => {
              openedActionId = id;
            },
          }),
        ),
      }),
    );
  });
  await flush();
  const getRoutinesListCallCount = () => routinesListCalls.length;
  assert(getRoutinesListCallCount() === 0, `expected 0 /api/routines calls when canReadRoutines=false, got ${getRoutinesListCallCount()}`);

  await React.act(async () => {
    root.render(
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(
          LocaleProvider,
          null,
          React.createElement(TodaysBriefCard, {
            hosted: true,
            canReadRoutines: true,
            pendingDecisions: sampleDecisions,
            onOpenDecision: (id: string) => {
              openedActionId = id;
            },
          }),
        ),
      }),
    );
  });
  await flush();
  assert(getRoutinesListCallCount() === 1, `expected 1 /api/routines call when canReadRoutines=true, got ${getRoutinesListCallCount()}`);

  const card = host.querySelector("[data-todays-brief-card]");
  assert(card !== null, "TodaysBriefCard renders when hosted=true with activity");
  const toggleBtn = card.querySelector<HTMLButtonElement>("button.steps-head");
  assert(toggleBtn?.getAttribute("aria-expanded") === "false", "TodaysBriefCard starts collapsed");
  assert(toggleBtn?.textContent?.includes("Today's Brief"), "Today's Brief heading present");
  assert(toggleBtn?.textContent?.includes("waiting on you (@guard)"), "summary includes @guard count");
  assert(toggleBtn?.textContent?.includes("quiet checks (0 tokens)"), "summary includes quiet checks");

  await clickEl(toggleBtn);
  assert(toggleBtn?.getAttribute("aria-expanded") === "true", "TodaysBriefCard expands on click");
  assert(card.textContent?.includes("Inbox Heartbeat · No changes"), "quiet check maps enum state to No changes");

  const decisionBtn = Array.from(card.querySelectorAll<HTMLButtonElement>("button.lnk")).find((b) =>
    b.textContent?.includes("Send weekly update email"),
  );
  await clickEl(decisionBtn);
  assert(openedActionId === "act_1", `expected act_1 opened, got ${openedActionId}`);

  const dismissBtn = card.querySelector<HTMLButtonElement>('button[aria-label="Dismiss"]');
  await clickEl(dismissBtn);
  assert(host.querySelector("[data-todays-brief-card]") === null, "Dismiss hides TodaysBriefCard");

  // 4. RoutinesTab Silent Heartbeat preset + Recent runs zero-token skip messages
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
