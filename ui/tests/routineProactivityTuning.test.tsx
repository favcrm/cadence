/**
 * CAD-3174 checks: Proactivity & Digest Tuning in RoutinesTab
 * - routineRunsView helpers (humanized run states, digest summary, filter pills)
 * - Daily Morning Brief live next_due_at / last_sent_date status
 * - Recent runs breakdown + interactive filters inside routine drawer
 * - Inline Proactivity & guardrails tuning form + read-only view in Overview
 */
import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type RoutinesTabType from "../src/features/agents/RoutinesTab";
import type { TabContext } from "../src/features/agents/AgentTabs";
import type * as RunsViewModule from "../src/features/agents/routineRunsView";
import type { Routine, RoutineRun } from "../src/lib/types";

declare const require: (id: string) => unknown;
declare const process: { exitCode?: number };
export {};

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`routineProactivityTuning assertion failed: ${msg}`);
}

type ModuleLoader = { prototype: { require: (this: unknown, id: string) => unknown } };

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const domWindow = new Window({ url: "http://127.0.0.1/agents/master?tab=routines" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLButtonElement",
    "HTMLSelectElement",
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
      value: name === "window" ? domWindow : domWindow[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"] as const) {
    Object.defineProperty(globalThis, name, {
      value: domWindow[name].bind(domWindow),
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
  const { describeRunState, summarizeRoutineRuns, filterRoutineRuns, isHeartbeatNotifyRoutine } =
    require("../src/features/agents/routineRunsView") as typeof RunsViewModule;
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
  const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { allowPrivateReads, resetPrivateSession } =
    require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const RoutinesTab = (require("../src/features/agents/RoutinesTab") as { default: typeof RoutinesTabType }).default;
  loader.prototype.require = originalRequire;

  resetPrivateSession();
  allowPrivateReads();

  const sampleRuns: RoutineRun[] = [
    {
      id: "run-1",
      routine_id: "rtn-hb",
      due_instant: 1796950000,
      trigger_source: "schedule",
      state: "waiting_approval",
      approved_rev: "fnv1a:1",
      approved_sha256: null,
      checklist_state: [{ id: "c1", label: "Confirm escalation post", requires_approval: true, state: "waiting_approval" }],
      script_output: null,
      message_id: null,
      error: null,
      started_at: 1796950000,
      finished_at: 1796950010,
    },
    {
      id: "run-2",
      routine_id: "rtn-hb",
      due_instant: 1796948200,
      trigger_source: "schedule",
      state: "skipped_empty",
      skip_reason: "no_changes",
      approved_rev: "fnv1a:1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: null,
      error: null,
      started_at: 1796948200,
      finished_at: 1796948201,
    },
    {
      id: "run-3",
      routine_id: "rtn-hb",
      due_instant: 1796946400,
      trigger_source: "schedule",
      state: "skipped_quiet_hours",
      approved_rev: "fnv1a:1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: null,
      error: null,
      started_at: 1796946400,
      finished_at: 1796946401,
    },
    {
      id: "run-4",
      routine_id: "rtn-hb",
      due_instant: 1796944600,
      trigger_source: "schedule",
      state: "failed",
      approved_rev: "fnv1a:1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: null,
      error: "Upstream Zendesk timeout",
      started_at: 1796944600,
      finished_at: 1796944605,
    },
    {
      id: "run-5",
      routine_id: "rtn-hb",
      due_instant: 1796942800,
      trigger_source: "schedule",
      state: "completed",
      approved_rev: "fnv1a:1",
      approved_sha256: null,
      checklist_state: [],
      script_output: null,
      message_id: "m1",
      error: null,
      started_at: 1796942800,
      finished_at: 1796942820,
    },
  ];

  // 1. Pure helper assertions.
  assert(describeRunState("completed").label === "Raised", "completed maps to Raised");
  assert(describeRunState("skipped_empty", "no_changes").label === "Held back · no changes", "no_changes label");
  assert(describeRunState("skipped_quiet_hours").label === "Held back · quiet hours", "quiet hours label");
  assert(describeRunState("skipped_busy").label === "Held back · agent busy", "busy label");
  assert(describeRunState("skipped_daily_cap").label === "Held back · daily cap", "daily cap label");

  const summary = summarizeRoutineRuns(sampleRuns);
  assert(summary.total === 5 && summary.raised === 2 && summary.held === 2 && summary.errors === 1, "summary counts match");
  assert(summary.zeroTokenCount === 2, "zeroTokenCount counts held runs");
  assert(filterRoutineRuns(sampleRuns, "all").length === 5, "all filter returns 5");
  assert(filterRoutineRuns(sampleRuns, "raised").length === 2, "raised filter returns 2");
  assert(filterRoutineRuns(sampleRuns, "held").length === 2, "held filter returns 2");
  assert(filterRoutineRuns(sampleRuns, "errors").length === 1, "errors filter returns 1");
  assert(
    isHeartbeatNotifyRoutine({ trigger_kind: "schedule", interval_mins: 30, inputs: { preset: "heartbeat" } }),
    "interval schedule is heartbeat-notify eligible",
  );
  assert(
    !isHeartbeatNotifyRoutine({ trigger_kind: "event", interval_mins: null, inputs: {} }),
    "event routine does not show heartbeat notify mode",
  );

  async function flush() {
    await React.act(async () => {
      await Promise.resolve();
      await new Promise((r) => setTimeout(r, 10));
    });
  }

  async function clickEl(el: Element | null | undefined) {
    assert(el, "expected element to click");
    await React.act(async () => {
      (el as HTMLElement).click();
    });
    await flush();
  }

  async function setInput(el: HTMLInputElement | HTMLSelectElement | null, value: string) {
    assert(el, "expected form control");
    await React.act(async () => {
      const proto = el instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
      const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
      if (setter) setter.call(el, value);
      else el.value = value;
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    });
  }

  const baseRoutine: Routine = {
    id: "rtn-hb",
    name: "Support Heartbeat",
    agent_alias: "assistant_personal_1",
    trigger_kind: "schedule",
    cron: null,
    interval_mins: 30,
    timezone: "Asia/Hong_Kong",
    active_hours: { start: "09:00", end: "18:00" },
    idle_only: true,
    max_runs_per_day: 12,
    max_runs: 50,
    bound_runs_used: 14,
    event_source: null,
    target_kind: "markdown",
    markdown_path: "wiki:global/playbooks/support-heartbeat.md",
    approved_rev: "fnv1a:1",
    current_rev: "fnv1a:1",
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
    next_due_at: 1796953600,
    last_run_at: 1796950000,
    last_run_state: "skipped_empty",
    created: 1796900000,
    updated: 1796950000,
    runs: sampleRuns,
  };

  let storedRoutine: Routine = baseRoutine;
  const updateCalls: Record<string, unknown>[] = [];
  const toasts: { kind: string; text: string }[] = [];

  (globalThis as Record<string, unknown>).fetch = async (urlRaw: unknown, init?: RequestInit) => {
    const url = new URL(String(urlRaw), "http://127.0.0.1");
    const method = (init?.method ?? "GET").toUpperCase();
    const json = (data: unknown, status = 200) =>
      new Response(JSON.stringify(data), { status, headers: { "content-type": "application/json" } });

    if (url.pathname === "/api/member-assistant/morning-brief-get" && method === "POST") {
      return json({
        brief: {
          enabled: true,
          time: "09:00",
          days: "weekdays",
          timezone: "Asia/Hong_Kong",
          is_default: false,
          next_due_at: 1796950800,
          last_sent_date: "2026-12-11",
        },
      });
    }
    if (url.pathname === "/api/routines" && method === "GET") {
      return json({ routines: [storedRoutine], staged_proposals: [], waiting_runs: [] });
    }
    if (url.pathname === "/api/routines/rtn-hb" && method === "GET") {
      return json({ routine: storedRoutine });
    }
    if (url.pathname === "/api/routines/rtn-hb/update" && method === "POST") {
      const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
      updateCalls.push(body);
      storedRoutine = {
        ...storedRoutine,
        active_hours: body.active_hours === null ? undefined : (body.active_hours as { start: string; end: string }),
        idle_only: typeof body.idle_only === "boolean" ? body.idle_only : storedRoutine.idle_only,
        max_runs_per_day: body.max_runs_per_day === null ? undefined : Number(body.max_runs_per_day),
        max_runs: body.max_runs === null ? undefined : Number(body.max_runs),
        inputs: (body.inputs as Record<string, unknown>) ?? storedRoutine.inputs,
      };
      return json({ ok: true, routine: storedRoutine });
    }
    if (url.pathname === "/api/connections") return json({ connections: [] });
    if (url.pathname === "/api/agent-endpoints") return json({ endpoints: [] });
    return json({ error: { message: `Unhandled ${method} ${url.pathname}` } }, 404);
  };

  const makeCtx = (writable = true): TabContext => ({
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
    writable,
    readOnlyReason: null,
    toast: (kind, text) => {
      toasts.push({ kind, text });
    },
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
  });

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  const renderTab = async (writable = true) => {
    await React.act(async () => {
      root.render(
        React.createElement(NavigationProvider, {
          adapter: hostNavigation,
          children: React.createElement(
            LocaleProvider,
            null,
            React.createElement(RoutinesTab, { c: makeCtx(writable) }),
          ),
        }),
      );
    });
    await flush();
  };

  await renderTab(true);

  // 2. Daily Morning Brief next_due_at & last_sent_date + row humanized Last run.
  const briefStatus = host.querySelector("[data-brief-schedule-status]");
  assert(briefStatus !== null, "Daily Morning Brief live schedule footer renders");
  assert(briefStatus.textContent?.includes("Next brief") && briefStatus.textContent?.includes("2026-12-11"), "brief shows Next brief and Last sent");

  const row = host.querySelector<HTMLButtonElement>("[data-record-id='rtn-hb']");
  assert(row !== null, "routine row renders");
  assert(row.textContent?.includes("Last run: Held back · 0 items"), "routine row shows humanized last_run_state");
  assert(!row.textContent?.includes("skipped_empty"), "routine row hides raw skipped_empty enum");
  const chips = Array.from(row.querySelectorAll(".rtn-guardrail-chip")).map((el) => el.textContent);
  assert(
    chips.includes("Active 09:00–18:00") && chips.includes("Idle only") && chips.includes("Max 12/day") && chips.includes("Max 50 total"),
    "existing guardrail chips stay intact",
  );

  // 3. Open routine drawer -> Recent runs tab & Digest breakdown + interactive filters.
  await clickEl(row);
  const drawer = document.querySelector("[data-drawer='routine']");
  assert(drawer !== null, "routine detail drawer opens");
  const runsTabBtn = Array.from(drawer.querySelectorAll<HTMLButtonElement>("[role='tab']")).find((b) =>
    b.textContent?.includes("Recent runs"),
  );
  await clickEl(runsTabBtn);

  const breakdown = drawer.querySelector("[data-digest-breakdown]");
  assert(breakdown !== null, "Digest breakdown card renders in Recent runs");
  assert(
    breakdown.textContent?.includes("5 runs · 2 raised · 2 held back") && breakdown.textContent?.includes("2 skipped · 0 LLM tokens"),
    "Digest breakdown shows accurate counts and 0 LLM token savings",
  );
  assert(!drawer.textContent?.includes("skipped_quiet_hours"), "raw skipped_quiet_hours enum is replaced");
  assert(drawer.textContent?.includes("Held back · quiet hours"), "humanized quiet hours pill renders");
  assert(drawer.querySelectorAll("[data-run-id]").length === 5, "all 5 runs visible initially");

  await clickEl(drawer.querySelector("[data-run-filter='held']"));
  assert(drawer.querySelectorAll("[data-run-id]").length === 2, "Held back filter narrows list to 2 runs");

  await clickEl(drawer.querySelector("[data-run-filter='errors']"));
  assert(drawer.querySelectorAll("[data-run-id]").length === 1, "Errors filter narrows list to 1 failed run");

  // 4. Overview -> inline Proactivity & guardrails validation + save via updateRoutine.
  const overviewTabBtn = Array.from(drawer.querySelectorAll<HTMLButtonElement>("[role='tab']")).find((b) =>
    b.textContent?.includes("Overview"),
  );
  await clickEl(overviewTabBtn);
  const guardrailsBox = drawer.querySelector("[data-routine-guardrails]");
  assert(guardrailsBox !== null, "Overview shows Proactivity & guardrails card");
  assert(guardrailsBox.textContent?.includes("Used 14 runs"), "bound_runs_used hint shown");

  const callCount = () => updateCalls.length;
  // Client validation: max_runs <= bound_runs_used (14) must refuse without network call.
  await setInput(guardrailsBox.querySelector<HTMLInputElement>("#rtn-edit-max-total"), "10");
  const saveGuardrailsBtn = Array.from(guardrailsBox.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent === "Save guardrails",
  );
  await clickEl(saveGuardrailsBtn);
  assert(callCount() === 0, "invalid max_runs <= bound_runs_used does not POST update");
  assert(guardrailsBox.textContent?.includes("greater than runs already used (14)"), "inline error explains used count");

  // Valid update: switch notify_mode, uncheck idle_only, lower max/day to 8, raise max_runs to 60.
  await setInput(guardrailsBox.querySelector<HTMLSelectElement>("#rtn-edit-notify"), "escalations_only");
  await setInput(guardrailsBox.querySelector<HTMLInputElement>("#rtn-edit-max-day"), "8");
  await setInput(guardrailsBox.querySelector<HTMLInputElement>("#rtn-edit-max-total"), "60");
  const checkboxes = Array.from(guardrailsBox.querySelectorAll<HTMLInputElement>("input[type='checkbox']"));
  await clickEl(checkboxes[1]!); // uncheck Idle only
  await clickEl(saveGuardrailsBtn);

  assert(callCount() === 1, "valid save dispatches one POST /api/routines/:id/update");
  assert(
    updateCalls[0]!.idle_only === false &&
      updateCalls[0]!.max_runs_per_day === 8 &&
      updateCalls[0]!.max_runs === 60 &&
      (updateCalls[0]!.inputs as Record<string, unknown>)?.notify_mode === "escalations_only",
    "updateRoutine payload carries edited proactivity & guardrail fields",
  );
  assert(toasts.some((item) => item.text === "Proactivity & guardrails updated."), "success toast emitted");

  // 5. Read-only mode hides mutating inputs & Save guardrails button.
  await renderTab(false);
  const roBox = document.querySelector("[data-routine-guardrails]");
  assert(roBox !== null, "read-only renders Proactivity & guardrails summary");
  assert(roBox.querySelectorAll("input, select, button").length === 0, "read-only view has no mutating controls");

  console.log("routine proactivity tuning tests passed");
}

main().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
