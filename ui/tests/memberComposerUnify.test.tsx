/** CAD-2811 frontend checks: member attachments, member model/effort picker, and unified AssistantComposer. */
declare function require<T = unknown>(name: string): T;

import type * as ReactModule from "react";
import type { Root } from "react-dom/client";
import type * as AssistantComposerModule from "../src/features/app-shell/chat/AssistantComposer";
import type * as AssistantModelStateModule from "../src/features/app-shell/chat/assistantModelState";
import type * as AgentSurfaceModule from "../src/features/home/AgentSurface";
import type * as FormModelModule from "../src/features/home/formModel";
import type * as CanvasDrawerModule from "../src/features/canvas/CanvasDrawer";
import type * as CanvasStoreModule from "../src/features/canvas/canvasStore";
import type * as MemberChatModule from "../src/features/home/MemberChat";
import type * as MemberThreadModule from "../src/features/home/memberThread";
import type * as LocaleModule from "../src/lib/locale";
import type * as PrivateSessionModule from "../src/lib/privateSession";
import type * as ResourcesModule from "../src/lib/resources";
import type { MasterModels, MasterState } from "../src/lib/types";
import type * as SseModule from "../src/lib/sse";
import { waitForDom } from "./waitForDom";

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

async function main(): Promise<void> {
  const { Window } = require<{ Window: new (options: { url: string }) => Record<string, any> }>("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  const pointerCtor = win.PointerEvent ?? win.MouseEvent;
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLButtonElement",
    "HTMLDialogElement",
    "HTMLInputElement",
    "HTMLTextAreaElement",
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
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  // Sequential lost-reply/reload fixture only; contention is covered in real Chrome.
  Object.defineProperty(win.navigator, "locks", {
    value: {
      request: async <T,>(_name: string, optionsOrRun: LockOptions | ((lock: object) => T), run?: (lock: object) => T) =>
        (typeof optionsOrRun === "function" ? optionsOrRun : run!)({}),
    },
    configurable: true,
  });
  Object.defineProperty(globalThis, "PointerEvent", { value: pointerCtor, configurable: true, writable: true });
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
  }
  Object.defineProperty(globalThis, "requestAnimationFrame", {
    value: win.requestAnimationFrame.bind(win),
    configurable: true,
  });
  Object.defineProperty(globalThis, "cancelAnimationFrame", {
    value: win.cancelAnimationFrame.bind(win),
    configurable: true,
  });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });

  const loader = require<{ prototype: { require: (this: unknown, id: string) => unknown } }>("module");
  const originalRequire = loader.prototype.require;
  let onMasterStreamEvent: (() => void) | undefined;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    if (id.endsWith("/lib/sse")) {
      const sse = originalRequire.call(this, id) as typeof SseModule;
      return {
        ...sse,
        subscribeSse(options: Parameters<typeof sse.subscribeSse>[0]) {
          return sse.subscribeSse({
            ...options,
            onEvent(event) {
              options.onEvent(event);
              if (event.type === "master") onMasterStreamEvent?.();
            },
          });
        },
      };
    }
    return originalRequire.call(this, id);
  };

  let masterStatePayload: Record<string, unknown> = {
    alias: "master",
    provider: "cadence",
    endpoint_kind: "durable_object",
    live: true,
    model: "thinkingmachines/inkling-2-mini",
    model_label: "Inkling 2 Mini",
    effort: "low",
    commands: ["stop", "model", "effort"],
    session: { id: "tc_member_home_1" },
    turn: null,
    queue: [],
  };
  let masterStateStatus = 200;
  let sendStatus = 200;
  let conversationId = "tc_member_home_1";
  let memberStateConversation: string | undefined;
  let memberStateRequested: (() => void) | undefined;
  let historyEntries: Array<Record<string, unknown>> = [];
  let decisionRows: unknown[] = [];
  let loseReminderResponse = false;
  let loseRepeatReply = false;
  let loseCancelReply = false;
  let failRoutineLookup = false;
  let pendingLookup: Promise<Response> | undefined;
  const scheduledRepeatIds = new Set<string>();
  let repeatSettled: "cancelled" | "posted" | undefined;
  let onPostingRecheck: (() => void) | undefined;
  let directReminder: {
    id: string; status: string; reminder_state: string; reminder_text: string;
    reminder_schedule: { text: string; timezone: string; at: string }; next_due_at: number;
  } | null = null;
  let holdMasterState: (() => void) | null = null;
  let masterStateGate: Promise<void> | null = null;
  const streamControllers: Array<ReadableStreamDefaultController<Uint8Array>> = [];
  let onStreamOpened: (() => void) | undefined;
  const requests: Array<{ method: string; url: string; body?: unknown }> = [];

  const serverModelsPayload: MasterModels = {
    current: { model: "thinkingmachines/inkling-2-mini", effort: "low" },
    models: [
      {
        id: "deepseek/deepseek-v4.1-flash-1017",
        label: "DeepSeek V4.1 Flash",
        is_default: true,
        efforts: [],
        default_effort: null,
      },
      {
        id: "thinkingmachines/inkling-2-mini",
        label: "Inkling 2 Mini",
        is_default: false,
        efforts: ["low", "medium", "high"],
        default_effort: "low",
      },
    ],
    efforts: ["low", "medium", "high"],
  };

  Object.defineProperty(globalThis, "fetch", {
    value: async (input: string | URL, init?: { method?: string; body?: string }) => {
      const rawUrl = typeof input === "string" ? input : input.toString();
      const url = new URL(rawUrl, "http://localhost");
      const method = init?.method ?? "GET";
      const parsedBody = init?.body ? (JSON.parse(init.body) as unknown) : undefined;
      requests.push({ method, url: `${url.pathname}${url.search}`, body: parsedBody });
      if (directReminder && url.pathname === `/api/routines/${directReminder.id}`) {
        if (pendingLookup) return pendingLookup;
        if (failRoutineLookup) return Response.json({ error: { code: "unavailable" } }, { status: 503 });
        if (onPostingRecheck) {
          if (directReminder.reminder_state === "posting") {
            const posting = directReminder;
            directReminder = { ...directReminder, reminder_state: "posted" };
            return Response.json({ routine: posting });
          }
          onPostingRecheck();
          onPostingRecheck = undefined;
        }
        return Response.json({ routine: directReminder });
      }
      if (directReminder && url.pathname === `/api/routines/${directReminder.id}/update`) {
        const { reminder } = parsedBody as { reminder: {
          action: string; request_id?: string; schedule?: NonNullable<typeof directReminder>["reminder_schedule"];
        } };
        if (reminder.action === "repeat") {
          if (!reminder.schedule || !reminder.request_id || directReminder.reminder_state !== "posted") {
            return Response.json({ error: { code: "reminder_not_actionable" } }, { status: 409 });
          }
          const state = scheduledRepeatIds.has(reminder.request_id) ? repeatSettled ?? "scheduled" : "scheduled";
          scheduledRepeatIds.add(reminder.request_id);
          if (loseRepeatReply) throw new TypeError("connection lost after scheduling");
          if (state === "cancelled") return Response.json({ error: { code: "reminder_cancelled", message: "This reminder was cancelled." } }, { status: 409 });
          return Response.json({ ok: true, routine: {
            ...directReminder, id: `rtn_${reminder.request_id}`, status: state === "scheduled" ? "on" : "paused", reminder_state: state,
            reminder_schedule: reminder.schedule,
          } });
        }
        directReminder = {
          ...directReminder, status: reminder.action === "cancel" ? "paused" : "on",
          reminder_state: reminder.action === "cancel" ? "cancelled" : "scheduled",
          ...(reminder.schedule && { reminder_text: reminder.schedule.text, reminder_schedule: reminder.schedule }),
        };
        if (loseCancelReply && reminder.action === "cancel") throw new TypeError("connection lost after cancelling");
        return Response.json({ ok: true, routine: directReminder });
      }
      if (url.pathname === "/api/assist/actions") {
        return Response.json({ actions: decisionRows });
      }
      if (url.pathname.startsWith("/api/assist/actions/") && url.pathname.endsWith("/approve")) {
        if (loseReminderResponse) throw new TypeError("connection lost after approval");
        return Response.json({ error: { code: "owner_required" } }, { status: 409 });
      }

      if (url.pathname === "/api/member-assistant/state") {
        memberStateRequested?.();
        return new Response(
          JSON.stringify({
            conversation_id: memberStateConversation ?? conversationId,
            assistant: {
              org: "org_1",
              sub: "user_member",
              assistant_id: "asst_1",
              alias: "assistant",
              conversation_id: memberStateConversation ?? conversationId,
              state: "active",
              bootstrap_state: "complete",
              identity: { name: "Nova", tone: null, look: "robot", revision: 1 },
            },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.pathname === "/api/member-assistant/history") {
        return new Response(
          JSON.stringify({
            conversation: { id: conversationId, alias: "assistant" },
            entries: historyEntries,
            cursor: historyEntries.length > 0 ? "csc1_cur1" : null,
            before_cursor: historyEntries.length > 0 ? "csc1_bef1" : null,
            more_before: false,
            more_after: false,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.pathname === "/api/threads/master/messages") {
        if (sendStatus !== 200) return Response.json({ error: { code: "refused", message: "refused" } }, { status: sendStatus });
        return Response.json({ ok: true, message: (parsedBody as { message: string }).message });
      }
      if (url.pathname === "/api/member-assistant/send") {
        if (sendStatus !== 200) {
          return new Response(JSON.stringify({ error: { code: "bad_request", message: "refused" } }), {
            status: sendStatus,
            headers: { "content-type": "application/json" },
          });
        }
        const payload = parsedBody as { message: string };
        return new Response(JSON.stringify({ message: payload.message, state: "queued" }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.pathname === "/api/master/state") {
        if (masterStateGate) await masterStateGate;
        return new Response(JSON.stringify(masterStatePayload), {
          status: masterStateStatus,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.pathname === "/api/master/models") {
        return new Response(JSON.stringify(serverModelsPayload), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.pathname === "/api/master/command") {
        const payload = parsedBody as { command: string; arg?: string };
        if (payload.command === "model") {
          masterStatePayload = { ...masterStatePayload, model: payload.arg, model_label: payload.arg };
        } else if (payload.command === "effort") {
          masterStatePayload = { ...masterStatePayload, effort: payload.arg };
        }
        return new Response(JSON.stringify({ ok: true, result: "Updated." }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.pathname === "/api/agents") {
        return new Response(
          JSON.stringify({
            daemon: "reachable",
            agents: [],
            profiles: [],
            totals: null,
            by_issue: {},
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.pathname === "/api/team/members") {
        return new Response(JSON.stringify({ members: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.pathname === "/api/threads/master/stream") {
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            streamControllers.push(controller);
            onStreamOpened?.();
            controller.enqueue(new TextEncoder().encode("event: open\ndata: {}\n\n"));
          },
        });
        return new Response(body, { headers: { "content-type": "text/event-stream" } });
      }
      return new Response(JSON.stringify({}), { status: 404, headers: { "content-type": "application/json" } });
    },
    configurable: true,
    writable: true,
  });

  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<{ createRoot: (host: Element) => Root }>("react-dom/client");
  const { LocaleProvider } = require<typeof LocaleModule>("../src/lib/locale");
  const { allowPrivateReads, pausePrivateReads, resetPrivateSession } = require<typeof PrivateSessionModule>(
    "../src/lib/privateSession",
  );
  const MemberChat = require<typeof MemberChatModule>("../src/features/home/MemberChat").default;
  const AgentSurface = require<typeof AgentSurfaceModule>("../src/features/home/AgentSurface").default;
  const CanvasDrawer = require<typeof CanvasDrawerModule>("../src/features/canvas/CanvasDrawer").default;
  const { resources } = require<typeof ResourcesModule>("../src/lib/resources");
  const AssistantComposer = require<typeof AssistantComposerModule>(
    "../src/features/app-shell/chat/AssistantComposer",
  ).default;
  const { isBareMasterStreamSnapshot, mergeMasterStreamSnapshot } = require<typeof AssistantModelStateModule>(
    "../src/features/app-shell/chat/assistantModelState",
  );
  const { memberThreadStore, memberWrite, sendToAssistant } = require<typeof MemberThreadModule>(
    "../src/features/home/memberThread",
  );

  allowPrivateReads();

  // 0. Pure stream-merge contract checks (CAD-2817).
  const canonical: MasterState = {
    alias: "master",
    provider: "cadence",
    endpoint_kind: "durable_object",
    live: true,
    identity: { name: "Nova", tone: null, look: "robot", revision: "1" },
    model: "thinkingmachines/inkling-2-mini",
    model_label: "Inkling 2 Mini",
    effort: "low",
    commands: ["stop", "model", "effort"],
    session: { id: "tc_member_home_1" },
    turn: null,
    queue: [],
  };
  const bareSse: MasterState = {
    alias: "master",
    provider: "cadence",
    endpoint_kind: "durable_object",
    live: true,
    identity: { name: "Nova", tone: null, look: "robot", revision: "1" },
    model: "thinkingmachines/inkling-2-mini",
    model_label: "thinkingmachines/inkling-2-mini",
    effort: null,
    commands: ["new", "stop"],
    session: { id: "tc_member_home_1" },
    turn: { state: "working", message: "m-1", conversation: "tc_member_home_1", position: null },
    queue: [],
  };
  assert(isBareMasterStreamSnapshot(bareSse), "bare DO SSE frame detected via missing model/effort commands");
  assert(!isBareMasterStreamSnapshot(canonical), "canonical frame with model/effort is not bare");
  const mergedBare = mergeMasterStreamSnapshot(canonical, bareSse);
  assert(
    JSON.stringify(mergedBare.commands) === JSON.stringify(["stop", "model", "effort"]) &&
      mergedBare.effort === "low" &&
      mergedBare.model_label === "Inkling 2 Mini" &&
      mergedBare.turn?.message === "m-1",
    "mergeMasterStreamSnapshot preserves commands, effort, and label on bare DO frame",
  );
  const enrichedClear = mergeMasterStreamSnapshot(canonical, {
    ...canonical,
    model: "deepseek/deepseek-v4.1-flash-1017",
    model_label: "deepseek/deepseek-v4.1-flash-1017",
    effort: null,
    commands: ["stop", "model", "effort"],
  });
  assert(
    enrichedClear.effort === null && enrichedClear.model === "deepseek/deepseek-v4.1-flash-1017",
    "mergeMasterStreamSnapshot applies authoritative reset from enriched SSE frame",
  );

  // 1. Test `sendToAssistant` sends optional attachments and preserves them on pending row.
  const scope = "sess_1:user_member";
  const chfId = "chf-0123456789abcdef0123456789abcdef";
  sendStatus = 400;
  const failedReceipt = await sendToAssistant(scope, "Read report", "msg-att-retry", undefined, [
    { id: chfId, name: "report.csv", size: 120, mime: "text/csv" },
  ]);
  assert(!failedReceipt.ok, "400 settles failure cleanly");
  const pendingRow = memberThreadStore(scope).get().data?.pending.find((p) => p.message === "msg-att-retry");
  assert(
    pendingRow?.attachments?.length === 1 && pendingRow.attachments[0]?.id === chfId,
    "pending row stores attachments for retry",
  );
  sendStatus = 200;
  const okReceipt = await sendToAssistant(scope, "Read report", "msg-att-retry", undefined, pendingRow?.attachments);
  assert(okReceipt.ok, "retry with stored pending attachments succeeds");
  const sentReq = requests.filter((r) => r.url === "/api/member-assistant/send").at(-1);
  assert(
    JSON.stringify(sentReq?.body) ===
      JSON.stringify({ text: "Read report", message: "msg-att-retry", attachments: [{ id: chfId }] }),
    "member-assistant/send payload carries attachments",
  );

  const formScope = "sess_form:user_member";
  const formStore = memberThreadStore(formScope);
  memberWrite(formStore, () => ({ exists: true, entries: [], pending: [], conversation: conversationId }));
  const formRefs = [{ kind: "surface", id: "42", form: "e1234567-89ab-4def-8123-456789abcdef" }];
  sendStatus = 400;
  const refusedForm = await sendToAssistant(formScope, "Form answer", "form-message", undefined, undefined, { refs: formRefs, conversation: conversationId });
  assert(!refusedForm.ok, "a refused form answer is not sent");
  const failedForm = formStore.get().data?.pending.find((p) => p.message === "form-message");
  assert(failedForm?.state === "failed" && failedForm.refs?.[0].form === formRefs[0].form, "failed form retains its canonical ref");
  sendStatus = 200;
  const retriedForm = await sendToAssistant(formScope, failedForm.text, failedForm.message, undefined, undefined, { refs: failedForm.refs!, conversation: failedForm.conversation! });
  assert(retriedForm.ok, "same form answer retry accepts a matching thread receipt");
  const formRequests = requests.filter((r) => r.url === "/api/threads/master/messages");
  assert(formRequests.length === 2 && JSON.stringify(formRequests[0].body) === JSON.stringify(formRequests[1].body), "retry preserves the complete form envelope");
  assert(JSON.stringify(formRequests[1].body) === JSON.stringify({ text: "Form answer", message: "form-message", refs: formRefs, conversation: conversationId }), "form answer targets the verified conversation and canonical form");
  assert(!requests.some((r) => r.url === "/api/member-assistant/send" && (r.body as { message?: string })?.message === "form-message"), "form answer never falls back to unscoped send");
  const rejected = await sendToAssistant(formScope, "Form answer", "wrong-conversation", undefined, undefined, { refs: formRefs, conversation: "another" });
  assert(!rejected.ok && requests.filter((r) => r.url === "/api/threads/master/messages").length === 2, "mismatched conversation is rejected before transport");
  const beforeUnknown = requests.length;
  sendStatus = 500;
  const unknownForm = await sendToAssistant(formScope, "Another answer", "form-unknown", undefined, undefined, { refs: formRefs, conversation: conversationId });
  assert(!unknownForm.ok && unknownForm.unconfirmed, "a server error does not claim the form answer was refused");
  sendStatus = 400;
  const unknownRetry = await sendToAssistant(formScope, "Another answer", "form-unknown", undefined, undefined, { refs: formRefs, conversation: conversationId });
  assert(!unknownRetry.ok && unknownRetry.unconfirmed, "a retry refusal cannot erase an earlier uncertain delivery");
  const unknownRequests = requests.slice(beforeUnknown).filter(({ method, url }) =>
    method === "POST" && (url === "/api/threads/master/messages" || url === "/api/member-assistant/send"));
  assert(unknownRequests.length === 2 && unknownRequests.every((r) => r.url === "/api/threads/master/messages") &&
    JSON.stringify(unknownRequests[0].body) === JSON.stringify(unknownRequests[1].body),
    "uncertain retry resends the identical envelope without an unscoped fallback");
  sendStatus = 200;

  // 2. Mount MemberChat and verify attach + model select + effort pill render & work scoped to tc_member_home_1.
  const host: Element = win.document.createElement("div");
  win.document.body.appendChild(host);
  const formPayload = {
    form: formRefs[0].form, form_seq: 42, form_state: "open",
    a2ui: { version: "1.0", createSurface: {
      surfaceId: "member-form",
      components: [
        { id: "root", component: "Column", children: ["name", "submit", "label"] },
        { id: "name", component: "TextField", label: "Name", value: { "@path": "/name" } },
        { id: "submit", component: "Button", child: "label", action: { event: { name: "answer", context: { name: { "@path": "/name" } } } } },
        { id: "label", component: "Text", text: "Send answer" },
      ],
      dataModel: { name: "Alice" },
    } },
  };
  const breakdownItems = [{ label: "Infra", amount: 300 }, { label: "Inference", amount: 700 }];
  const breakdownRef = { kind: "surface", id: "43", form: "e1234567-89ab-4def-8123-456789abcdee" };
  const breakdownPayload = {
    form: breakdownRef.form, form_seq: 43, form_state: "open",
    a2ui: { version: "1.0", createSurface: {
      surfaceId: "member-budget",
      catalogId: "https://cadencecloud.app/catalogs/chat/v2.json",
      components: [
        { id: "root", component: "Column", children: ["breakdown", "submit", "label"] },
        { id: "breakdown", component: "Breakdown", items: { "@path": "/items" }, currency: "USD" },
        { id: "submit", component: "Button", child: "label", action: { event: { name: "save", context: { allocation: { "@path": "/items" } } } } },
        { id: "label", component: "Text", text: "Save allocation" },
      ],
      dataModel: { items: breakdownItems },
    } },
  };
  const { ACTION_MARK } = require<typeof FormModelModule>("../src/features/home/formModel");
  const findButton = (label: string) =>
    Array.from(host.querySelectorAll("button")).find((button) => button.textContent?.trim() === label);
  const mountMemberSurface = async (scope: string, canvas = false, wikiEnabled = false) => {
    const root = createRoot(host);
    let timeout: ReturnType<typeof setTimeout> | undefined;
    const stateRead = new Promise<void>((resolve, reject) => {
      memberStateRequested = resolve;
      timeout = setTimeout(() => reject(new Error("member state request did not start")), 2000);
    });
    try {
      await React.act(async () => {
        root.render(React.createElement(LocaleProvider, null,
          React.createElement("div", { "data-canvas-main": "" },
            React.createElement(MemberChat, { scope, readOnly: false, wikiEnabled, onOpenIssue: () => undefined }),
          ),
          canvas ? React.createElement(CanvasDrawer, { hosted: true, wikiEnabled }) : null,
        ));
      });
      await React.act(async () => {
        // Await the scheduled request instead of assuming mount `act` ran the timer.
        await stateRead;
        await memberThreadStore(scope).refresh();
      });
    } finally {
      clearTimeout(timeout);
      memberStateRequested = undefined;
    }
    return root;
  };

  // This fixture's agents roster has no personal profile row. The bound
  // private assistant still gives the member a way to open their reminders.
  const reminderShortcutRoot = await mountMemberSurface("sess_reminder_shortcut:user_member");
  try {
    const shortcut = host.querySelector<HTMLAnchorElement>('a[href="/agents/assistant?tab=routines#reminders"]');
    assert(shortcut?.textContent?.trim() === "Reminders", "private Home links to Reminders without a personal roster row");
  } finally {
    await React.act(async () => { reminderShortcutRoot.unmount(); });
  }

  const messagePosts = (from: number) => requests.slice(from).filter(({ method, url }) =>
    method === "POST" && (url === "/api/threads/master/messages" || url === "/api/member-assistant/send"));
  for (const { key, payload, label, ref, edited, context } of [
    { key: "form", payload: formPayload, label: "Send answer", ref: formRefs[0], edited: "Quinn", context: { name: "Quinn" } },
    { key: "breakdown", payload: breakdownPayload, label: "Save allocation", ref: breakdownRef,
      edited: "450", context: { allocation: [{ label: "Infra", amount: 450 }, breakdownItems[1]] } },
  ]) {
    const surface = { id: `csrid_${key}_1`, role: "agent", kind: "surface", text: "Please answer", payload };
    historyEntries = [surface];
    const scope = `sess_${key}_ui:user_member`;
    const surfaceRoot = await mountMemberSurface(scope);
    const answerButton = findButton(label);
    assert(answerButton && !answerButton.disabled, `member sees an enabled ${key} answer`);
    const field = host.querySelector<HTMLInputElement>('[data-form-state="open"] input[type="text"]');
    const setValue = Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")?.set;
    assert(field && setValue, `${key} has an editable field`);
    await React.act(async () => {
      setValue.call(field, edited);
      field.dispatchEvent(new win.Event("input", { bubbles: true }));
    });
    const from = requests.length;
    sendStatus = key === "form" ? 400 : 503;
    await React.act(async () => { answerButton.click(); });
    const [first, extra] = messagePosts(from);
    assert(first?.url === "/api/threads/master/messages" && !extra, `${key} sends one conversation-scoped request`);
    const body = first.body as { message?: string; text?: string; conversation?: string; refs?: unknown };
    assert(body.message && body.text && body.conversation === conversationId &&
      JSON.stringify(body.refs) === JSON.stringify([ref]), `${key} sends its bound reference in the member conversation`);
    const actionAt = body.text.indexOf(ACTION_MARK);
    assert(actionAt !== -1 && JSON.stringify(JSON.parse(body.text.slice(actionAt + ACTION_MARK.length)).action.context) === JSON.stringify(context),
      `${key} sends its structured action context`);
    assert(host.querySelector('[data-form-state="failed"]'), `refused ${key} answer is shown as failed`);
    if (key === "breakdown") assert(host.textContent?.includes("Delivery unconfirmed"), "unavailable Breakdown transport does not claim delivery was refused");
    const retryButton = findButton("Retry");
    assert(retryButton, `failed ${key} answer offers retry`);
    sendStatus = 200;
    await React.act(async () => { retryButton.click(); });
    const afterRetry = messagePosts(from);
    assert(afterRetry.length === 2 && afterRetry[1].url === first.url &&
      JSON.stringify(afterRetry[1].body) === JSON.stringify(body), `${key} retry sends a second request with the same id, text, reference and conversation`);
    assert(host.querySelector('[data-pending="sent"]') && host.querySelector('[data-form-state="sending"]') && !findButton("Retry"),
      `accepted ${key} retry is queued, not shown as answered before the thread confirms it`);
    historyEntries = [surface, {
      id: `csrid_${key}_answer`, role: "member", kind: "message", text: body.text,
      message: body.message, payload: { refs: [ref] },
    }];
    await React.act(async () => { await memberThreadStore(scope).refresh(); });
    assert(host.querySelector('[data-form-state="sent"]') && !host.querySelector("[data-pending]"),
      `stored ${key} reply confirms its card and clears the pending row`);
    await React.act(async () => { surfaceRoot.unmount(); });

    historyEntries = [surface];
    memberStateConversation = "tc_different_home";
    const blockedRoot = await mountMemberSurface(`${scope}:mismatch`);
    const blockedButton = findButton(label);
    assert(blockedButton?.disabled, `${key} is disabled when the verified conversation differs from history`);
    const blockedFrom = requests.length;
    await React.act(async () => { blockedButton.click(); });
    assert(messagePosts(blockedFrom).length === 0, `a conversation mismatch makes no ${key} request`);
    if (key === "form") {
      const composer = host.querySelector<HTMLFormElement>("form[data-composer]");
      const text = composer?.querySelector("textarea");
      const setText = Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set;
      assert(composer && text && setText && !text.disabled, "a blocked card leaves the plain composer editable");
      await React.act(async () => {
        setText.call(text, "Please keep going.");
        text.dispatchEvent(new win.Event("input", { bubbles: true }));
      });
      const submit = composer.querySelector<HTMLButtonElement>('button[type="submit"]');
      assert(submit && !submit.disabled, "a blocked card leaves plain Send available");
      await React.act(async () => { submit.click(); });
      const [plainPost, extraPost] = messagePosts(blockedFrom);
      const plainBody = plainPost?.body as { text?: string; refs?: unknown; conversation?: string } | undefined;
      assert(plainPost?.url === "/api/member-assistant/send" && !extraPost && plainBody?.text === "Please keep going." &&
        plainBody.refs === undefined && plainBody.conversation === undefined,
        "plain chat uses the ordinary member send route without a surface reference");
    }
    await React.act(async () => { blockedRoot.unmount(); });
    memberStateConversation = undefined;

    const nativeRoot = createRoot(host);
    const nativeConversation = "tc_native_master";
    resources.masterThread.write(() => ({ exists: true, entries: [], pending: [], conversation: nativeConversation }));
    const { a2ui } = payload;
    await React.act(async () => {
      nativeRoot.render(React.createElement(LocaleProvider, null, React.createElement(AgentSurface, {
        entry: { seq: Number(ref.id), role: "agent", kind: "surface", text: surface.text, payload: { a2ui } },
        status: { state: "open" },
      })));
    });
    const nativeButton = findButton(label);
    assert(nativeButton && !nativeButton.disabled, `legacy owner/native ${key} remains interactive`);
    const nativeFrom = requests.length;
    await React.act(async () => { nativeButton.click(); });
    const [nativePost, duplicate] = messagePosts(nativeFrom);
    const nativeBody = nativePost?.body as { conversation?: string; refs?: unknown } | undefined;
    assert(nativePost?.url === first.url && !duplicate && nativeBody?.conversation === nativeConversation &&
      JSON.stringify(nativeBody.refs) === JSON.stringify([{ kind: "surface", id: ref.id }]),
      `legacy owner/native ${key} sends to master with a sequence-only reference`);
    await React.act(async () => { nativeRoot.unmount(); });
  }

  // CAD-3089: replay the hosted operator → tools → tagged view → untagged final message.
  const { canvasSnapshot: memberCanvas, resetCanvas: clearMemberCanvas, openIssueView } =
    require<typeof CanvasStoreModule>("../src/features/canvas/canvasStore");
  const viewScope = "sess_canvas_reply:user_member";
  const beforeHistory = historyEntries;
  const beforeViewport = { width: win.innerWidth, height: win.innerHeight };
  historyEntries = [];
  win.happyDOM.setWindowSize({ width: 1440, height: 900 });
  const viewRoot = await mountMemberSurface(viewScope);
  try {
    const input = host.querySelector("textarea");
    const composer = host.querySelector("form[data-composer]");
    assert(input && composer, "personal composer is available");
    await React.act(async () => {
      Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(input, "Open the release view");
      input.dispatchEvent(new win.Event("input", { bubbles: true }));
    });
    const from = requests.length;
    await React.act(async () => { composer.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true })); });
    const [send] = messagePosts(from);
    const message = (send?.body as { message?: string } | undefined)?.message;
    assert(message, "read the identity of the local member send");
    historyEntries = [
      { id: "csrid_release_send", role: "operator", kind: "message", text: "Open the release view", message },
      { id: "csrid_release_call", role: "agent", kind: "tool_call", text: "canvas_open" },
      { id: "csrid_release_tool", role: "agent", kind: "tool_result", text: "Stored view" },
      { id: "csrid_release_view", role: "agent", kind: "view_ref", text: "Release view", message, payload: {
        v: 1, app: "reports", app_label: "Reports", install_id: "install_reports", screen_tag: "main", section: "main",
        title: "Release view", params: { project: "platform", release: "qa" },
      } },
    ];
    await React.act(async () => { await memberThreadStore(viewScope).refresh(); });
    assert(!memberCanvas().open, "the app view stays unopened before its completion");
    historyEntries = [...historyEntries,
      { id: "csrid_release_thinking", role: "agent", kind: "thinking", text: "Check the returned view scope." },
      { id: "csrid_release_comment", role: "agent", kind: "assistant_text", text: "The requested dashboard is read-only." },
      { id: "csrid_release_result", role: "agent", kind: "turn_result", text: "Release view ready" },
    ];
    await React.act(async () => { await memberThreadStore(viewScope).refresh(); });
    const view = memberCanvas();
    assert(view.open && JSON.stringify(view.tabs.find((tab) => tab.id === view.active)?.app?.route.params) ===
      JSON.stringify({ project: "platform", release: "qa" }), "hosted untagged completion opens the scoped app view");
  } finally {
    await React.act(async () => { viewRoot.unmount(); });
    clearMemberCanvas();
    historyEntries = beforeHistory;
    win.happyDOM.setWindowSize(beforeViewport);
  }

  // CAD-3090: replay operator send -> wiki_ref -> untagged turn_result in MemberChat with wikiEnabled true/false.
  for (const enabled of [false, true]) {
    const wikiScope = `sess_wiki_reply_${enabled ? "on" : "off"}:user_member`;
    const prevEntries = historyEntries;
    const prevSize = { width: win.innerWidth, height: win.innerHeight };
    historyEntries = [];
    win.happyDOM.setWindowSize({ width: 1440, height: 900 });
    const wikiRoot = await mountMemberSurface(wikiScope, false, enabled);
    try {
      const input = host.querySelector("textarea");
      const composer = host.querySelector("form[data-composer]");
      assert(input && composer, "personal composer is available for wiki replay");
      await React.act(async () => {
        Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(input, "Search company wiki");
        input.dispatchEvent(new win.Event("input", { bubbles: true }));
      });
      const from = requests.length;
      await React.act(async () => { composer.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true })); });
      const [send] = messagePosts(from);
      const message = (send?.body as { message?: string } | undefined)?.message;
      assert(message, "read the identity of the local member wiki send");
      historyEntries = [
        { id: "csrid_wiki_send", role: "operator", kind: "message", text: "Search company wiki", message },
        { id: "csrid_wiki_call", role: "agent", kind: "tool_call", text: "board_canvas_open" },
        { id: "csrid_wiki_tool", role: "agent", kind: "tool_result", text: "Opened wiki search" },
        { id: "csrid_wiki_ref", role: "agent", kind: "wiki_ref", text: "Wiki search: company", message, payload: {
          v: 1, mode: "search", query: "company", title: "company", scope: "global", filter: "all",
        } },
        { id: "csrid_wiki_thinking", role: "agent", kind: "thinking", text: "Summarize wiki matches." },
        { id: "csrid_wiki_comment", role: "agent", kind: "assistant_text", text: "Opened company wiki matches." },
        { id: "csrid_wiki_result", role: "agent", kind: "turn_result", text: "Wiki search ready" },
      ];
      await React.act(async () => { await memberThreadStore(wikiScope).refresh(); });
      const snap = memberCanvas();
      if (enabled) {
        assert(snap.open && snap.tabs.find((tab) => tab.id === snap.active)?.wiki?.mode === "search" &&
          snap.tabs.find((tab) => tab.id === snap.active)?.wiki?.query === "company",
          "CAD-3090: MemberChat opens requested wiki_ref on untagged hosted completion when wikiEnabled=true");
      } else {
        assert(!snap.open && snap.tabs.length === 0, "CAD-3090: MemberChat keeps wiki_ref closed when wikiEnabled=false");
      }
    } finally {
      await React.act(async () => { wikiRoot.unmount(); });
      clearMemberCanvas();
      historyEntries = prevEntries;
      win.happyDOM.setWindowSize(prevSize);
    }
  }

  historyEntries = [{ id: "csrid_no_ref", role: "agent", kind: "surface", text: "Readable fallback", payload: { a2ui: formPayload.a2ui } }];
  const noRefRoot = createRoot(host);
  await React.act(async () => {
    noRefRoot.render(React.createElement(LocaleProvider, null, React.createElement(MemberChat, {
      scope: "sess_missing_ref:user_member", readOnly: false, onOpenIssue: () => undefined,
    })));
  });
  await waitForDom(() => assert(host.textContent?.includes("Readable fallback"), "fallback appears"), 2000);
  assert(host.textContent?.includes("Readable fallback") && !Array.from(host.querySelectorAll("button")).some((button) => button.textContent?.trim() === "Send answer"), "missing member form ref displays text without submit");
  await React.act(async () => { noRefRoot.unmount(); });
  historyEntries = [{ id: "csrid_read_only", role: "agent", kind: "surface", text: "Please answer", payload: formPayload }];
  const readOnlyRoot = createRoot(host);
  await React.act(async () => {
    readOnlyRoot.render(React.createElement(LocaleProvider, null, React.createElement(MemberChat, {
      scope: "sess_read_only:user_member", readOnly: true, onOpenIssue: () => undefined,
    })));
  });
  await waitForDom(() => assert(Array.from(host.querySelectorAll("button")).some((button) => button.textContent?.trim() === "Send answer"), "read-only form appears"), 2000);
  const readOnlyAnswer = Array.from(host.querySelectorAll("button")).find((button) => button.textContent?.trim() === "Send answer");
  assert(readOnlyAnswer?.disabled, "read-only member cannot submit the form");
  assert(!host.querySelector('a[href="/agents/assistant?tab=routines#reminders"]'), "read-only Home does not offer the Reminders shortcut");
  await React.act(async () => { readOnlyRoot.unmount(); });

  // A member's projected history supplies identity, never the model's reusable surfaceId.
  const snapshot = (title: string, form: string | null, content: Record<string, unknown>, extra?: { id: string; component: string; text?: string; variant?: string }) => ({
    id: `csrid_${title}`, role: "agent", kind: "surface", text: title,
    payload: {
      ...(form ? { form } : {}),
      a2ui: { createSurface: {
        surfaceId: "same-model-id", catalogId: "https://cadencecloud.app/catalogs/chat/v2.json",
        components: [
          { id: "root", component: "Column", children: extra?.id === "auxiliary" ? ["title", "content", "auxiliary"] : ["title", "content"] },
          { id: "title", component: "Text", text: title },
          ...(extra ? [extra] : []),
          { id: "content", ...content },
        ],
      } },
    },
  });
  const checked = [{ label: "Checked", value: "2" }];
  const metric = { component: "MetricStrip", items: checked, windows: [
    { window: "Day", kpis: checked },
    { window: "Week", kpis: [{ label: "Checked", value: "7" }] },
  ] };
  const first = { id: "first", title: "First", details: [{ label: "Trade-off", value: "Faster" }] };
  const second = { id: "second", title: "Second", details: [{ label: "Trade-off", value: "Cheaper" }] };
  const table = {
    component: "DataTable", filterColumn: "group", disclosureKey: "note", totalCount: 12,
    columns: [{ key: "item", label: "Check", sortable: true }, { key: "group", label: "Group" }],
    rows: [
      { item: "Zulu", group: "Hot", note: "Zulu detail" },
      { item: "Alpha", group: "Hot", note: "Alpha detail" },
      { item: "Other", group: "Cold", note: "Other detail" },
    ],
  };
  historyEntries = [
    snapshot("Signal", "01234567-89ab-4def-8123-456789abc001", metric),
    snapshot("Checks", "01234567-89ab-4def-8123-456789abc002", table),
    snapshot("Choices", "01234567-89ab-4def-8123-456789abc003", {
      component: "OptionCompare", options: [first, second],
    }),
    snapshot("Legacy snapshot", null, metric),
    snapshot("Unsupported snapshot", "01234567-89ab-4def-8123-456789abc004", { component: "Badge" }),
    snapshot("Malformed metric", "01234567-89ab-4def-8123-456789abc005", { component: "MetricStrip" }),
    snapshot("Mixed metric", "01234567-89ab-4def-8123-456789abc006", metric, { id: "auxiliary", component: "Badge" }),
    snapshot("Fixed window", "01234567-89ab-4def-8123-456789abc007", { component: "MetricStrip", window: "Previous month", items: checked },
      { id: "auxiliary", component: "Text", variant: "caption", text: "Verified runs only" }),
    snapshot("Second table", "01234567-89ab-4def-8123-456789abc008", { ...table, rows: [{ item: "Second check", group: "Hot", note: "Second detail" }] }),
    snapshot("Base timeframe", "01234567-89ab-4def-8123-456789abc014", { ...metric, window: "Previous half year" }),
    snapshot("Empty table", "01234567-89ab-4def-8123-456789abc009", { ...table, rows: [], totalCount: 0 }),
    snapshot("Partial window", "01234567-89ab-4def-8123-456789abc010", { ...metric, windows: [{ window: "Day", kpis: [...checked, { label: "Missing value" }] }] }),
    snapshot("Partial series", "01234567-89ab-4def-8123-456789abc011", { ...metric, windows: [{ window: "Day", kpis: checked, series: [{ label: "First", value: 1 }, { label: "Missing value" }] }] }),
    snapshot("Partial comparison", "01234567-89ab-4def-8123-456789abc012", { component: "OptionCompare", options: [{ ...first, details: [...first.details, { label: "Missing value" }] }, second] }),
    snapshot("Duplicate component", "01234567-89ab-4def-8123-456789abc013", metric, { id: "content", component: "Badge" }),
    snapshot("Object table cell", "01234567-89ab-4def-8123-456789abc015", { ...table, rows: [{ item: { label: "Invalid" }, group: "Hot" }] }),
    snapshot("Missing table cell", "01234567-89ab-4def-8123-456789abc016", { ...table, rows: [{ group: "Hot" }] }),
    snapshot("Invalid chart secondary", "01234567-89ab-4def-8123-456789abc017", {
      component: "MiniChart", data: [{ label: "Day", value: 7, secondary: "bad" }],
    }),
    snapshot("Invalid window secondary", "01234567-89ab-4def-8123-456789abc018", {
      ...metric, windows: [{ window: "Day", kpis: checked, series: [{ label: "Day", value: 7, secondary: "bad" }] }],
    }),
    snapshot("Invalid KPI delta", "01234567-89ab-4def-8123-456789abc019", {
      ...metric, items: [{ label: "Checked", value: "2", delta: 3 }],
    }),
    snapshot("Valid chart secondary", "01234567-89ab-4def-8123-456789abc020", {
      component: "MiniChart", data: [{ label: "Day", value: 7, secondary: 0 }],
    }),
    snapshot("Numeric disclosure column", "01234567-89ab-4def-8123-456789abc021", {
      component: "DataTable", columns: [{ key: "amount", label: "Amount", kind: "number" }], rows: [{ amount: 42 }], disclosureKey: "amount",
    }),
    snapshot("Too many KPIs", "01234567-89ab-4def-8123-456789abc022", {
      component: "MetricStrip", items: Array.from({ length: 9 }, (_, index) => ({ label: `KPI ${index}`, value: "1" })),
    }),
    snapshot("Unknown KPI field", "01234567-89ab-4def-8123-456789abc023", {
      component: "MetricStrip", items: [{ ...checked[0], unexpected: "data" }],
    }),
    snapshot("Single unnamed window", "01234567-89ab-4def-8123-456789abc024", {
      ...metric, windows: [{ window: "", kpis: [{ label: "Unnamed-window KPI", value: "17" }] }],
    }),
  ];
  const canvasRoot = await mountMemberSurface(`${scope}:canvas`, true);
  const canvasDrawer = () => host.querySelector<HTMLElement>("[data-canvas-drawer]");
  const click = async (button: HTMLButtonElement | undefined | null) => {
    assert(button && !button.disabled, "the expected control is available");
    await React.act(async () => { button.click(); });
  };
  const buttonIn = (parent: Element | null, name: string) => Array.from(parent?.querySelectorAll("button") ?? [])
    .find((button) => button.getAttribute("aria-label") === name ||
      (button.querySelector(".surface-opt-head strong") ?? button).textContent?.replace(/^✓\s*/, "").trim() === name);
  const signal = buttonIn(host, "Open in canvas: Signal");
  const checks = buttonIn(host, "Open in canvas: Checks");
  const choices = buttonIn(host, "Open in canvas: Choices");
  assert(signal && checks && choices && !canvasDrawer() &&
    host.querySelectorAll('button[aria-label^="Open in canvas:"]').length === 10,
  "only complete, supported, identified read-only history cards offer Open; legitimate empty tables still qualify");
  for (const title of ["Object table cell", "Missing table cell", "Invalid chart secondary", "Invalid window secondary", "Invalid KPI delta", "Too many KPIs", "Unknown KPI field"]) {
    assert(host.textContent?.includes(title) && !buttonIn(host, `Open in canvas: ${title}`), `${title} stays inline`);
  }
  const openedFrom = requests.length;
  await click(buttonIn(host, "Open in canvas: Valid chart secondary"));
  assert(canvasDrawer()?.querySelector(".surface-chart-legend")?.textContent?.includes("Secondary"),
    "Canvas retains a valid chart's zero-valued secondary series");
  await click(buttonIn(host, "Open in canvas: Numeric disclosure column"));
  assert(canvasDrawer()?.querySelector("tbody td")?.textContent === "42" && !canvasDrawer()?.querySelector("details"),
    "a numeric column that shares the disclosure key opens and retains its cell");
  await click(signal);
  await click(signal);
  await click(buttonIn(canvasDrawer(), "Week"));
  assert(buttonIn(signal.closest("section"), "Week")?.getAttribute("aria-pressed") === "true",
    "Canvas timeframe also changes the originating metrics card");
  await click(checks);
  await click(buttonIn(canvasDrawer(), "Hot"));
  await click(buttonIn(canvasDrawer(), "Check"));
  const tableRows = Array.from(checks.closest("section")?.querySelectorAll("tbody td:first-child") ?? []).map((cell) => cell.firstChild?.textContent);
  assert(JSON.stringify(tableRows) === JSON.stringify(["Alpha", "Zulu"]),
    "Canvas table filter and sort also change the originating table");
  assert(canvasDrawer()?.textContent?.includes("2 of 12"), "Canvas distinguishes displayed rows from the full result");
  const firstDisclosure = canvasDrawer()?.querySelector<HTMLDetailsElement>("details");
  assert(firstDisclosure, "the first table offers row details");
  firstDisclosure.open = true;
  await click(canvasDrawer()?.querySelector<HTMLButtonElement>("thead th:first-child button"));
  const sortedDisclosures = Array.from(canvasDrawer()?.querySelectorAll<HTMLDetailsElement>("details") ?? []);
  assert(sortedDisclosures[0]?.textContent?.includes("Zulu detail") && !sortedDisclosures[0].open &&
    sortedDisclosures[1]?.textContent?.includes("Alpha detail") && sortedDisclosures[1].open,
  "sorting moves the open disclosure with its original row");
  sortedDisclosures[0].open = true; // The next table has the same stored row index as Zulu.
  await click(buttonIn(host, "Open in canvas: Second table"));
  const secondDisclosure = canvasDrawer()?.querySelector<HTMLDetailsElement>("details");
  assert(secondDisclosure && !secondDisclosure.open, "switching tables does not carry over the other table's disclosure");
  const fixed = buttonIn(host, "Open in canvas: Fixed window");
  assert(fixed?.closest("section")?.textContent?.includes("Verified runs only"), "the chat card displays the metrics subtitle");
  await click(fixed);
  assert(canvasDrawer()?.textContent?.includes("Previous month") && canvasDrawer()?.textContent?.includes("Verified runs only"),
    "Canvas shows the fixed timeframe and original subtitle");
  await click(buttonIn(host, "Open in canvas: Base timeframe"));
  assert(canvasDrawer()?.textContent?.includes("Previous half year"), "Canvas labels the base period before choosing an alternative");
  await click(buttonIn(canvasDrawer(), "Day"));
  assert(!canvasDrawer()?.textContent?.includes("Previous half year"), "a matching selector now names the displayed period");
  await click(choices);
  await click(buttonIn(canvasDrawer(), "Second"));
  assert(buttonIn(choices.closest("section"), "Second")?.getAttribute("aria-pressed") === "true",
    "comparison highlight is shared with the originating card");
  assert(canvasDrawer()?.querySelectorAll('[role="tab"]').length === 8, "each opened stored card has one tab despite sharing a model id");
  await click(buttonIn(host, "Open in canvas: Single unnamed window"));
  assert(canvasDrawer()?.textContent?.includes("Unnamed-window KPI") && !canvasDrawer()?.querySelector('[aria-label="Timeframe"]'),
    "a canonical single unnamed window keeps its KPIs and needs no timeframe picker");
  assert(requests.length === openedFrom, "opening and using snapshots issues no request or reply");
  await React.act(async () => { pausePrivateReads(); });
  assert(!canvasDrawer(), "a private-read pause immediately removes snapshots from the drawer");
  await click(signal);
  assert(!canvasDrawer(), "a stale open cannot reveal a snapshot during a private-read pause");
  allowPrivateReads();
  await click(signal);
  assert(canvasDrawer(), "the same authenticated scope can reopen after the pause ends");
  const { canvasSnapshot, openAgentSurface } = require<typeof CanvasStoreModule>("../src/features/canvas/canvasStore");
  const beforeReset = canvasSnapshot();
  const staleView = beforeReset.tabs.find((tab) => tab.id === beforeReset.active)?.agentSurface?.view;
  assert(staleView, "capture the admitted Signal view before reset");
  await React.act(async () => { resetPrivateSession(); });
  assert(!canvasDrawer(), "confirmed identity reset independently closes open snapshots");
  allowPrivateReads();
  await React.act(async () => { canvasRoot.unmount(); });
  const readmittedRoot = await mountMemberSurface(`${scope}:canvas:readmitted`, true);
  const freshSignal = buttonIn(host, "Open in canvas: Signal");
  assert(freshSignal && canvasSnapshot().conversation === staleView.conversation,
    "the same stored card and conversation are visible after verification");
  await React.act(async () => {
    assert(!openAgentSurface(staleView, "Signal", freshSignal), "Canvas refuses the old view after reads are re-admitted in the same conversation");
  });
  await click(freshSignal);
  assert(buttonIn(canvasDrawer(), "Day")?.getAttribute("aria-pressed") === "true",
    "a newly admitted view of the same stored card opens without the old window selection");
  // The same stored history must remain operable when the open drawer
  // becomes a phone sheet without remounting the chat.
  win.innerWidth = 390;
  await React.act(async () => { win.dispatchEvent(new win.Event("resize")); });
  const back = buttonIn(canvasDrawer(), "Back to chat");
  assert(back && document.activeElement === back && canvasDrawer()?.getAttribute("aria-modal") === "true",
    "the narrow sheet takes focus instead of leaving the keyboard in the covered chat");
  await click(back);
  const frame = Promise.withResolvers<void>();
  requestAnimationFrame(() => frame.resolve());
  await frame.promise;
  assert(!canvasDrawer() && document.activeElement === freshSignal,
    "Back hands focus to the original history control once the chat is interactive again");
  await click(freshSignal);
  assert(canvasDrawer()?.contains(document.activeElement), "the same card can reopen as a focused phone sheet");
  win.innerWidth = 1024;
  await React.act(async () => { win.dispatchEvent(new win.Event("resize")); });
  assert(!canvasDrawer()?.hasAttribute("aria-modal") && !freshSignal.closest("[inert]") &&
    canvasDrawer()?.contains(document.activeElement),
  "widening the open drawer releases the chat and hands off focus from the removed Back button");
  win.innerWidth = 390;
  await React.act(async () => { win.dispatchEvent(new win.Event("resize")); });
  await click(buttonIn(canvasDrawer(), "Back to chat"));
  const closeFrame = Promise.withResolvers<void>();
  requestAnimationFrame(() => closeFrame.resolve());
  await closeFrame.promise;
  win.innerWidth = 1280;
  await React.act(async () => { win.dispatchEvent(new win.Event("resize")); });
  freshSignal.focus();
  await click(freshSignal);
  assert(canvasDrawer() && !canvasDrawer()?.hasAttribute("aria-modal") && document.activeElement === freshSignal,
    "widening while closed does not steal focus on the next desktop open");
  await React.act(async () => { readmittedRoot.unmount(); });
  const previousConversation = conversationId;
  conversationId = "tc_member_canvas_other";
  const changedRoot = await mountMemberSurface(`${scope}:canvas:next`, true);
  const nextSignal = buttonIn(host, "Open in canvas: Signal");
  assert(nextSignal && !canvasDrawer() && buttonIn(nextSignal.closest("section"), "Day")?.getAttribute("aria-pressed") === "true",
    "a new private conversation does not inherit a tab or its prior selection");
  await React.act(async () => { changedRoot.unmount(); });
  conversationId = previousConversation;
  historyEntries = [];

  const memberRootForChat = createRoot(host);

  await React.act(async () => {
    memberRootForChat.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(MemberChat, {
          scope,
          readOnly: false,
          onOpenIssue: () => undefined,
        }),
      ),
    );
  });

  await waitForDom(() => assert(host.querySelector("[data-composer-model]") && host.querySelector("[data-composer-effort]"), "member composer capabilities load"), 2000);
  const attachBtn = host.querySelector(".app-chat-attach") as HTMLButtonElement | null;
  const modelBtn = host.querySelector("[data-composer-model]") as HTMLButtonElement | null;
  const effortBtn = host.querySelector("[data-composer-effort]") as HTMLButtonElement | null;
  assert(attachBtn !== null && !attachBtn.disabled, "MemberChat enables file attach button");
  assert(modelBtn !== null && !modelBtn.disabled, "MemberChat renders enabled model selector pill");
  assert(effortBtn !== null && !effortBtn.disabled, "MemberChat renders enabled effort pill");
  assert(
    requests.some((r) => r.url === "/api/master/state?conversation=tc_member_home_1"),
    "MemberChat reads model capabilities scoped to its own conversation_id",
  );

  await React.act(async () => {
    effortBtn.click();
  });
  const mediumItem = (
    Array.from(win.document.body.querySelectorAll(".composer-pop-item")) as HTMLButtonElement[]
  ).find((el) => el.textContent?.includes("Med"));
  assert(mediumItem !== undefined, "MemberChat effort menu renders Med option");
  await React.act(async () => {
    mediumItem.click();
  });
  assert(
    requests.some(
      (r) =>
        r.method === "POST" &&
        r.url === "/api/master/command?conversation=tc_member_home_1" &&
        JSON.stringify(r.body) === JSON.stringify({ command: "effort", arg: "medium" }),
    ),
    "MemberChat picking effort sends conversation-scoped /api/master/command",
  );

  // 2b. Live regression: a bare DO SSE `event: master` frame MUST NOT wipe out model or effort pills.
  const memberStream = streamControllers.at(-1);
  assert(memberStream !== undefined, "MemberChat opened SSE stream");
  historyEntries = [
    { id: "csrid_live_1", role: "operator", kind: "message", text: "Working task", message: "m_live_1", created: new Date().toISOString() },
  ];
  const liveEvent = new Promise<void>((resolve) => { onMasterStreamEvent = resolve; });
  await React.act(async () => {
    memberStream.enqueue(
      new TextEncoder().encode(
        `event: master\ndata: ${JSON.stringify({
          alias: "master",
          provider: "cadence",
          endpoint_kind: "durable_object",
          live: true,
          model: "thinkingmachines/inkling-2-mini",
          model_label: "thinkingmachines/inkling-2-mini",
          effort: null,
          commands: ["new", "stop"],
          session: { id: "tc_member_home_1" },
          turn: { state: "working", message: "m_live_1", conversation: "tc_member_home_1", position: null },
          queue: [],
        })}\n\n`,
      ),
    );
  });
  await React.act(async () => { await liveEvent; });
  onMasterStreamEvent = undefined;
  const liveEffortBtn = host.querySelector("[data-composer-effort]") as HTMLButtonElement | null;
  assert(
    host.querySelector("[data-composer-model]") !== null &&
      liveEffortBtn !== null &&
      liveEffortBtn.getAttribute("aria-label")?.includes("Med") &&
      liveEffortBtn.querySelector(".effort-meter")?.getAttribute("data-bars") === "2",
    "bare DO SSE master frame keeps model & effort pills mounted with preserved Med effort",
  );

  // 2c. Unified Member UX: Stop button works on running turn, /effort command submits, and /new is refused locally.
  const stopBtn = host.querySelector('button[aria-label*="Stop"], button[title*="Stop"]') as HTMLButtonElement | null;
  assert(stopBtn !== null, "MemberChat renders Stop button during running turn");
  await React.act(async () => {
    stopBtn.click();
  });
  assert(
    requests.some(
      (r) =>
        r.method === "POST" &&
        r.url === "/api/master/command?conversation=tc_member_home_1" &&
        JSON.stringify(r.body) === JSON.stringify({ command: "stop", message: "m_live_1" }),
    ),
    "MemberChat Stop button sends conversation-scoped stop command",
  );

  const textarea = host.querySelector("textarea") as HTMLTextAreaElement;
  const form = host.querySelector("form[data-composer]") as HTMLFormElement;
  const setTextarea = (val: string) => {
    const setter = Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set;
    setter?.call(textarea, val);
    textarea.dispatchEvent(new win.Event("input", { bubbles: true }));
  };
  await React.act(async () => {
    setTextarea("/effort high");
  });
  await React.act(async () => {
    form.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true }));
  });
  assert(
    requests.some(
      (r) =>
        r.method === "POST" &&
        r.url === "/api/master/command?conversation=tc_member_home_1" &&
        JSON.stringify(r.body) === JSON.stringify({ command: "effort", arg: "high" }),
    ),
    "MemberChat slash /effort command hits conversation-scoped /api/master/command",
  );

  const cmdCountBeforeNew = requests.filter((r) => r.url.startsWith("/api/master/command")).length;
  await React.act(async () => {
    setTextarea("/new");
  });
  await React.act(async () => {
    form.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true }));
  });
  assert(
    requests.filter((r) => r.url.startsWith("/api/master/command")).length === cmdCountBeforeNew,
    "MemberChat blocks /new slash command locally without calling backend",
  );

  // 2d. Race condition: bare SSE master frame arrives BEFORE GET /api/master/state resolves.
  await React.act(async () => {
    memberRootForChat.unmount();
  });
  conversationId = "tc_member_race_1";
  historyEntries = [];
  masterStatePayload = {
    ...masterStatePayload,
    effort: "low",
    commands: ["stop", "model", "effort"],
    session: { id: "tc_member_race_1" },
    turn: null,
  };
  masterStateGate = new Promise<void>((resolve) => {
    holdMasterState = resolve;
  });
  const hostRace: Element = win.document.createElement("div");
  win.document.body.appendChild(hostRace);
  const rootRace = createRoot(hostRace);
  const raceOpened = new Promise<void>((resolve) => { onStreamOpened = resolve; });
  await React.act(async () => {
    rootRace.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(MemberChat, {
          scope: "sess_race:user_member",
          readOnly: false,
          onOpenIssue: () => undefined,
        }),
      ),
    );
  });
  await raceOpened;
  onStreamOpened = undefined;
  const raceStream = streamControllers.at(-1);
  assert(raceStream !== undefined, "race test opened SSE stream");
  let streamHandled: () => void = () => {};
  const streamEvent = new Promise<void>((resolve) => { streamHandled = resolve; });
  onMasterStreamEvent = streamHandled;
  await React.act(async () => {
    raceStream.enqueue(
      new TextEncoder().encode(
        `event: master\ndata: ${JSON.stringify({
          alias: "master",
          provider: "cadence",
          endpoint_kind: "durable_object",
          live: true,
          model: "thinkingmachines/inkling-2-mini",
          model_label: "thinkingmachines/inkling-2-mini",
          effort: null,
          commands: ["new", "stop"],
          session: { id: "tc_member_race_1" },
          turn: null,
          queue: [],
        })}\n\n`,
      ),
    );
  });
  await React.act(async () => { await streamEvent; });
  onMasterStreamEvent = undefined;
  await React.act(async () => {
    holdMasterState?.();
    masterStateGate = null;
  });
  await waitForDom(() => assert(hostRace.querySelector("[data-composer-model]") && hostRace.querySelector("[data-composer-effort]"), "canonical member capabilities load"), 2000);
  assert(
    hostRace.querySelector("[data-composer-model]") !== null &&
      hostRace.querySelector("[data-composer-effort]") !== null,
    "race condition resolved: model and effort pills mount once canonical /api/master/state lands",
  );
  await React.act(async () => {
    rootRace.unmount();
  });

  // 3. Graceful fallback when older server returns commands without model/effort.
  conversationId = "tc_member_legacy_1";
  masterStateStatus = 200;
  masterStatePayload = {
    ...masterStatePayload,
    commands: ["new", "stop"],
    session: { id: "tc_member_legacy_1" },
  };
  const hostLegacy: Element = win.document.createElement("div");
  win.document.body.appendChild(hostLegacy);
  const rootLegacy = createRoot(hostLegacy);
  await React.act(async () => {
    rootLegacy.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(MemberChat, {
          scope: "sess_legacy:user_member",
          readOnly: false,
          onOpenIssue: () => undefined,
        }),
      ),
    );
  });
  assert(
    hostLegacy.querySelector("[data-composer-model]") === null &&
      hostLegacy.querySelector("[data-composer-effort]") === null,
    "older commands: ['new','stop'] cleanly hides model & effort pills",
  );
  // Even when the server payload lists "new" in commands, MemberChat excludes /new from autocomplete and refuses it locally.
  const legacyTextarea = hostLegacy.querySelector("textarea") as HTMLTextAreaElement;
  const legacyForm = hostLegacy.querySelector("form[data-composer]") as HTMLFormElement;
  const setLegacyTextarea = (val: string) => {
    const setter = Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set;
    setter?.call(legacyTextarea, val);
    legacyTextarea.dispatchEvent(new win.Event("input", { bubbles: true }));
  };
  await React.act(async () => {
    setLegacyTextarea("/");
  });
  const legacySlashMenuText = hostLegacy.querySelector('[role="listbox"]')?.textContent ?? "";
  assert(!legacySlashMenuText.includes("/new"), "MemberChat excludes /new from slash autocomplete even if server advertises new");
  const legacyCmdCountBeforeNew = requests.filter((r) => r.url.startsWith("/api/master/command")).length;
  await React.act(async () => {
    setLegacyTextarea("/new");
  });
  await React.act(async () => {
    legacyForm.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true }));
  });
  assert(
    requests.filter((r) => r.url.startsWith("/api/master/command")).length === legacyCmdCountBeforeNew,
    "MemberChat refuses /new locally even when server advertises commands: ['new', 'stop']",
  );

  // 4. Unified AssistantComposer renders consistently in standalone compact & full capability modes.
  const hostUnified: Element = win.document.createElement("div");
  win.document.body.appendChild(hostUnified);
  const rootUnified = createRoot(hostUnified);
  await React.act(async () => {
    rootUnified.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(AssistantComposer, {
          density: "compact",
          block: null,
          onSend: () => undefined,
          attach: { enabled: true, reason: "" },
          modelPicker: {
            master: {
              alias: "master",
              provider: "cadence",
              endpoint_kind: "durable_object",
              live: true,
              identity: { name: "Assistant", tone: null, look: "robot", revision: "1" },
              model: "thinkingmachines/inkling-2-mini",
              effort: "low",
              commands: ["stop", "model", "effort"],
            },
            readOnly: false,
            canPickModel: true,
            canPickEffort: true,
            compact: true,
          },
        }),
      ),
    );
  });
  assert(
    hostUnified.querySelector(".app-chat-attach") !== null &&
      hostUnified.querySelector("[data-composer-model]") !== null &&
      hostUnified.querySelector("[data-composer-effort]") !== null,
    "unified AssistantComposer mounts attach, model, and effort together",
  );

  await React.act(async () => {
    rootLegacy.unmount();
    rootUnified.unmount();
  });

  // A member has no workspace approval rail. A private reminder still
  // opens from its originating turn, without exposing another action there.
  const { readFileSync } = require<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  const fixture = JSON.parse(readFileSync("tests/fixtures/chat-cards/reminder.json", "utf8"));
  const otherId = "b".repeat(32);
  decisionRows = [
    fixture.proposal,
    {
      id: otherId, tool: "app_call", status: "pending", createdAt: fixture.proposal.createdAt,
      input: { app: "crm", subject: "Unrelated workspace action", operation: "records.create", args: "{}" },
    },
  ];
  conversationId = "tc_member_reminders";
  historyEntries = [
    { id: "csrid_reminder_1", role: "operator", kind: "message", text: "Remind me tomorrow at nine." },
    { id: "csrid_reminder_2", role: "agent", kind: "tool_call", text: 'use_tool {"id":"cadence:reminder_propose"}' },
    { id: "csrid_reminder_3", role: "agent", kind: "tool_result", text: JSON.stringify(fixture.tool_result) },
    { id: "csrid_reminder_4", role: "agent", kind: "tool_result", text: JSON.stringify({ staged: true, action_id: otherId }) },
    { id: "csrid_reminder_5", role: "agent", kind: "turn_result", text: "Review the reminder below." },
  ];
  function reminderChat(scope: string, readOnly = false) {
    return React.createElement(LocaleProvider, null, React.createElement(MemberChat, {
      scope, viewerSub: "user_member", readOnly,
      onOpenIssue: (issue: string) => openIssueView({ issue }), decisions: false,
    }));
  }
  async function mountReminderChat(scope = "sess_reminders:user_member") {
    const reminderRoot = createRoot(host);
    await React.act(async () => { reminderRoot.render(reminderChat(scope)); });
    await waitForDom(() => assert(host.querySelector('[data-staged-review], [data-reminder-receipt], [data-card-kind="reminder-delivery"]'), "reminder appears"), 2000);
    return reminderRoot;
  }
  const originalNow = Date.now;
  let now = Date.parse("2026-12-03T12:00Z");
  Date.now = () => now;
  const memberRoot = await mountReminderChat();
  const proposal = host.querySelector<HTMLElement>(`[data-staged-id="${fixture.proposal.id}"] [data-staged-review]`);
  assert(proposal !== null, "member's private thread shows its reminder proposal");
  assert(host.querySelector(`[data-staged-id="${otherId}"]`) === null, "member reminder view does not surface unrelated decisions");
  assert(requests.some((r) => r.url === `/api/assist/actions?conversation=${conversationId}`), "action read stays bound to member conversation");
  await React.act(async () => { proposal?.click(); });
  const zone = win.document.querySelector("#reminder-zone") as HTMLInputElement | null;
  assert(zone?.value === "Asia/Hong_Kong", "member opens the existing reminder approval drawer");
  const at = win.document.querySelector("#reminder-at") as HTMLInputElement | null;
  assert(at !== null, "member can edit the date and time");
  const text = win.document.querySelector("#reminder-text") as HTMLTextAreaElement | null;
  assert(text !== null, "member can edit the reminder text");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")?.set?.call(at, "2030-02-02T10:30+08:00");
    at.dispatchEvent(new win.Event("input", { bubbles: true }));
    Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(text, "Remember the revised plan");
    text.dispatchEvent(new win.Event("input", { bubbles: true }));
    text.dispatchEvent(new win.Event("change", { bubbles: true }));
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")?.set?.call(zone, "Asia/Singapore");
    zone.dispatchEvent(new win.Event("input", { bubbles: true }));
    zone.dispatchEvent(new win.Event("change", { bubbles: true }));
    at.dispatchEvent(new win.Event("change", { bubbles: true }));
  });
  const drawer = win.document.querySelector('[data-drawer="staged"]') as HTMLElement;
  assert(drawer.textContent?.includes("2 Feb 10:30"), "the next occurrence reflects the edited day and time");
  const approve = Array.from(drawer.querySelectorAll("button")).find((button) => button.textContent?.trim() === "Approve");
  assert(approve !== undefined, "the edited reminder can be approved");
  now += 1000;
  await React.act(async () => { approve.click(); });
  await waitForDom(() => assert(drawer.textContent?.includes("The reminder was not scheduled."), "refusal is rendered"), 2000);
  assert(drawer.textContent?.includes("The reminder was not scheduled."), "an explicit access refusal does not claim another person decided");
  loseReminderResponse = true;
  await React.act(async () => { approve.click(); });
  await waitForDom(() => assert(drawer.textContent?.includes("Check again"), "lost response is rendered"), 2000);
  assert(drawer.textContent?.includes("Check again"), "a lost response calls for a status check");
  const approvalsBeforeRemount = requests.filter((r) => r.method === "POST" && r.url.includes(`/api/assist/actions/${fixture.proposal.id}/approve`)).length;
  assert(approvalsBeforeRemount === 2, "only the refused and lost approvals were submitted");
  await React.act(async () => { memberRoot.unmount(); });
  const remounted = await mountReminderChat();
  await React.act(async () => {
    host.querySelector<HTMLElement>(`[data-staged-id="${fixture.proposal.id}"] [data-staged-review]`)?.click();
  });
  const reopened = win.document.querySelector('[data-drawer="staged"]') as HTMLElement;
  assert(reopened?.textContent?.includes("Check again"), "remount keeps the unresolved approval, rather than offering to resubmit");
  const reopenedAt = reopened.querySelector<HTMLInputElement>("#reminder-at");
  const reopenedText = reopened.querySelector<HTMLTextAreaElement>("#reminder-text");
  const reopenedZone = reopened.querySelector<HTMLInputElement>("#reminder-zone");
  assert(reopenedAt?.value === "2030-02-02T10:30+08:00" && reopenedAt.disabled, "unconfirmed approval retains the submitted date");
  assert(reopenedText?.value === "Remember the revised plan" && reopenedText.disabled, "unconfirmed approval retains the submitted text");
  assert(reopenedZone?.value === "Asia/Singapore" && reopenedZone.disabled, "unconfirmed approval retains the submitted time zone");
  assert(requests.filter((r) => r.method === "POST" && r.url.includes(`/api/assist/actions/${fixture.proposal.id}/approve`)).length === approvalsBeforeRemount, "remount does not submit a second transaction");
  await React.act(async () => { remounted.unmount(); });
  const eventFixture = JSON.parse(readFileSync("tests/fixtures/chat-cards/reminder-ticket-status.json", "utf8"));
  loseReminderResponse = false;
  decisionRows = [{ ...eventFixture.proposal, input: { ...eventFixture.proposal.input, already_at_target: false } }];
  conversationId = "tc_member_event_reminders";
  historyEntries = [
    { id: "csrid_event_1", role: "operator", kind: "message", text: "Remind me when CAD-3005 is done." },
    { id: "csrid_event_2", role: "agent", kind: "tool_call", text: 'use_tool {"id":"cadence:reminder_propose"}' },
    { id: "csrid_event_3", role: "agent", kind: "tool_result", text: JSON.stringify(eventFixture.tool_result) },
    { id: "csrid_event_4", role: "agent", kind: "turn_result", text: "Review the reminder below." },
  ];
  const eventRoot = await mountReminderChat("sess_event_reminders:user_member");
  await React.act(async () => {
    host.querySelector<HTMLElement>(`[data-staged-id="${eventFixture.proposal.id}"] [data-staged-review]`)?.click();
  });
  const eventDrawer = win.document.querySelector('[data-drawer="staged"]') as HTMLElement;
  assert(eventDrawer?.textContent?.replace(/[\u2066-\u2069]/g, "").includes("When CAD-3005 next moves to done"), "event review names the next transition even when the ticket is not already at the target");
  assert(eventDrawer.textContent?.includes("Once") && eventDrawer.textContent.includes("private chat"), "event review shows once and private delivery");
  assert(!eventDrawer.querySelector("#reminder-zone, #reminder-at, #reminder-day, #reminder-time"), "event review has no time controls");
  const eventText = eventDrawer.querySelector<HTMLTextAreaElement>("#reminder-text");
  assert(eventText !== null, "event text is editable");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(eventText, "Revised event reminder");
    eventText.dispatchEvent(new win.Event("input", { bubbles: true }));
    eventText.dispatchEvent(new win.Event("change", { bubbles: true }));
  });
  const eventApprove = Array.from(eventDrawer.querySelectorAll("button")).find((button) => button.textContent?.trim() === "Approve");
  assert(eventApprove !== undefined, "event reminder can be approved");
  now += 1000;
  await React.act(async () => { eventApprove.click(); });
  const eventRequest = requests.find((r) => r.method === "POST" && r.url.includes(`/api/assist/actions/${eventFixture.proposal.id}/approve`));
  assert(JSON.stringify(eventRequest?.body) === JSON.stringify({ reminder: { text: "Revised event reminder" } }), "event approval submits only edited text");
  await React.act(async () => { eventRoot.unmount(); });

  const scheduledFixture = JSON.parse(readFileSync("tests/fixtures/chat-cards/reminder-scheduled.json", "utf8"));
  conversationId = "tc_member_direct_reminder";
  directReminder = {
    ...scheduledFixture.one_time.reminder,
    status: "on", reminder_state: "scheduled", reminder_text: scheduledFixture.one_time.reminder.text,
    reminder_schedule: { text: scheduledFixture.one_time.reminder.text, at: "2030-02-01T09:00+08:00", timezone: "Asia/Hong_Kong" },
  };
  decisionRows = [];
  historyEntries = [
    { id: "csrid_direct_1", role: "operator", kind: "message", text: "Remind me to send the print proofs." },
    { id: "csrid_direct_2", role: "agent", kind: "tool_call", text: 'use_tool {"id":"cadence:reminder_propose"}', payload: { tool_use_id: "reminder-use" } },
    { id: "csrid_direct_3", role: "agent", kind: "tool_result", text: JSON.stringify(scheduledFixture.one_time), payload: { tool_use_id: "reminder-use" } },
    { id: "csrid_direct_4", role: "agent", kind: "turn_result", text: "I’ll remind you." },
    { id: "csrid_direct_5", role: "operator", kind: "message", text: JSON.stringify(scheduledFixture.ticket) },
  ];
  failRoutineLookup = true;
  const directRoot = await mountReminderChat("sess_direct_reminder:user_member");
  const receipt = host.querySelector("[data-reminder-receipt]");
  if (!receipt) throw new Error("expected a receipt from the saved personal reminder");
  assert(receipt.textContent?.includes(scheduledFixture.one_time.reminder.text), "the saved private receipt identifies the scheduled task");
  assert(receipt.textContent?.includes("Asia/Hong_Kong"), "the receipt exposes the reminder's time zone");
  assert(host.querySelectorAll("[data-reminder-receipt]").length === 1 && !host.querySelector("[data-staged-review]"), "only the tool's receipt is actionable; no confirmation remains");
  assert(receipt.textContent?.includes("Reminder status unavailable"), "a historical receipt cannot make a stale claim about current status");
  const retry = Array.from(receipt.querySelectorAll("button")).find((button) => button.textContent === "Retry");
  if (!retry) throw new Error("expected a retry for the authoritative reminder lookup");
  failRoutineLookup = false;
  await React.act(async () => { retry.click(); });
  await waitForDom(() => assert(Array.from(receipt.querySelectorAll("button")).some((button) => button.textContent?.trim() === "Edit"), "reminder reload completes"), 2000);
  async function reminderButton(name: string, scope: ParentNode = document) {
    const button = Array.from(scope.querySelectorAll("button")).find((element) =>
      element.textContent?.trim() === name || element.getAttribute("aria-label") === name);
    if (!button) throw new Error(`expected '${name}' in the reminder flow`);
    await React.act(async () => { button.click(); });
  }
  if (!directReminder) throw new Error("expected the saved reminder");
  const originalReminder = directReminder;
  const returnToChat = async (target: Window | Document) => {
    await React.act(async () => { target.dispatchEvent(new win.Event(target === window ? "focus" : "visibilitychange")); });
  };
  const earlier = Promise.withResolvers<Response>();
  pendingLookup = earlier.promise;
  await returnToChat(window);
  const pendingAction = receipt.querySelector<HTMLButtonElement>("[data-reminder-actions] button");
  assert(pendingAction?.disabled, "the previous schedule is not actionable while Home checks its status");
  pendingLookup = undefined;
  directReminder = { ...originalReminder, reminder_state: "cancelled", status: "paused" };
  await returnToChat(document);
  const assertCancelled = () => assert(receipt.textContent?.includes("Cancelled") && !receipt.querySelector('[aria-label="Cancel reminder"]') &&
    receipt.querySelector('[aria-label="Undo cancellation"]'), "returning to Home picks up another tab's cancellation");
  await waitForDom(assertCancelled, 2000);
  await React.act(async () => { earlier.resolve(Response.json({ routine: originalReminder })); });
  assertCancelled();
  directReminder = originalReminder;
  await returnToChat(window);
  assert(receipt.textContent?.includes("Scheduled") && !receipt.querySelector('[aria-label="Undo cancellation"]'),
    "returning focus also picks up a remote restoration");
  await reminderButton("Edit");
  const editText = document.querySelector<HTMLTextAreaElement>("textarea[aria-label='Reminder'], [data-reminder-controls] textarea, [data-drawer] textarea");
  if (!editText) throw new Error("an existing reminder opens editable details without a scheduling approval");
  assert(receipt.contains(editText) && editText.value === scheduledFixture.one_time.reminder.text &&
    !receipt.querySelector("[data-reminder-actions]") && !receipt.textContent?.includes("Scheduled"),
    "editing replaces the summary and cancellation action inside the same receipt");
  const calendar = receipt.querySelector<HTMLButtonElement>("button[aria-haspopup='dialog']");
  if (!calendar) throw new Error("expected an in-board reminder calendar");
  await React.act(async () => { calendar.click(); });
  const firstDay = document.activeElement;
  assert(firstDay?.getAttribute("data-date") === "2030-02-01", "opening the calendar focuses the saved day");
  await React.act(async () => {
    firstDay?.dispatchEvent(new win.KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
  });
  const previousDay = document.activeElement;
  if (previousDay?.getAttribute("data-date") !== "2030-01-31") throw new Error("Left crosses the month boundary by one day");
  await React.act(async () => { (previousDay as HTMLElement).click(); });
  assert(document.activeElement === calendar,
    "choosing a date returns to the trigger in the draft, without submitting");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(editText, "Send the new print proofs");
    editText.dispatchEvent(new win.Event("input", { bubbles: true }));
    editText.dispatchEvent(new win.Event("change", { bubbles: true }));
  });
  directReminder = { ...originalReminder, reminder_schedule: { ...originalReminder.reminder_schedule, text: "Updated in another tab" } };
  await returnToChat(window);
  assert(editText.value === "Send the new print proofs" && receipt.querySelector<HTMLButtonElement>("button[type=submit]")?.disabled,
    "refresh preserves the draft but prevents overwriting a concurrent edit");
  directReminder = originalReminder;
  await returnToChat(document);
  await reminderButton("Save");
  assert(receipt.textContent?.includes("Send the new print proofs"), "saving updates the existing receipt");
  const savedSchedule = directReminder?.reminder_schedule;
  assert(savedSchedule && "at" in savedSchedule && savedSchedule.at === "2030-01-31T09:00+08:00" &&
    savedSchedule.timezone === "Asia/Hong_Kong", "picking a day preserves the reminder's wall time and zone");
  const composer = host.querySelector("textarea");
  const cancel = receipt.querySelector<HTMLButtonElement>('button[aria-label="Cancel reminder"]');
  if (!composer || !cancel) throw new Error("expected the Home composer and cancellation action");
  await React.act(async () => {
    cancel.click();
    composer.focus();
  });
  assert(document.activeElement === composer, "a cancellation response cannot move focus from the composer to Undo");
  assert(receipt.textContent?.includes("Reminder cancelled."), "the receipt announces its confirmed cancellation");
  await reminderButton("Undo cancellation");
  assert(receipt.textContent?.includes("Reminder restored."), "the receipt announces its confirmed restoration");
  const calls = requests.filter((request) => request.method === "POST" && request.url === `/api/routines/${scheduledFixture.one_time.reminder.id}/update`);
  assert(calls.length === 3, "Edit, Cancel and Undo address the same server record");
  assert(JSON.stringify(calls[1]?.body) === JSON.stringify({ reminder: { action: "cancel" } }), "cancelling records a reversible cancellation");
  assert(JSON.stringify(calls[2]?.body) === JSON.stringify({ reminder: { action: "restore" } }), "undo restores the existing reminder");
  await reminderButton("Edit", receipt);
  const suspended = receipt.querySelector("textarea");
  if (!suspended) throw new Error("expected the restored reminder editor");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(suspended, "Keep this unsaved draft");
    suspended.dispatchEvent(new win.Event("input", { bubbles: true }));
  });
  pendingLookup = Promise.resolve(Response.json({ routine: { ...directReminder, reminder_schedule: undefined } }));
  await returnToChat(window);
  assert(receipt.textContent?.includes("Reminder management is unavailable.") && !receipt.querySelector("button[type=submit]"),
    "a missing schedule suspends the editor rather than offering a stale Save");
  pendingLookup = undefined;
  directReminder = { ...directReminder, status: "paused", reminder_state: "cancelled" };
  await returnToChat(document);
  await reminderButton("Undo cancellation", receipt);
  assert(receipt.querySelector("textarea")?.value === "Keep this unsaved draft" &&
    receipt.querySelector<HTMLButtonElement>("button[type=submit]")?.disabled === false,
    "Undo resumes the draft suspended by a cancellation in another tab");
  await reminderButton("Back", receipt);
  loseCancelReply = true;
  await reminderButton("Cancel reminder");
  assert(receipt.textContent?.includes("connection lost after cancelling"), "a lost cancel response is not reported as confirmed");
  const undo = receipt.querySelector<HTMLButtonElement>('button[aria-label="Undo cancellation"]');
  assert(undo && !undo.disabled, "a fresh read exposes Undo after a lost cancellation response");
  loseCancelReply = false;
  await reminderButton("Undo cancellation");
  if (!directReminder) throw new Error("expected a reminder to post");
  directReminder = { ...directReminder, reminder_state: "posting" };
  const postingRechecked = new Promise<void>((resolve, reject) => {
    const deadline = setTimeout(() => reject(new Error("The open receipt did not recheck posting")), 2_000);
    onPostingRecheck = () => { clearTimeout(deadline); resolve(); };
  });
  const briefEntry = JSON.parse(readFileSync("tests/fixtures/chat-cards/morning-brief.json", "utf8"));
  historyEntries = [...historyEntries,
    { id: "csrid_posted_1", role: "system", kind: "reminder", text: directReminder.reminder_text, message: `${directReminder.id}:1896138000` },
    { id: "csrid_posted_2", role: "system", kind: "reminder", message: "morning_brief:sample:2030-01-31",
      text: "**Morning Brief (2030-01-31)**\n\n**Blocked tickets (1)**\n- OPS-1 [proj] (P1/doing): Fix cancelled reminders\n\n**Routine alerts (1)**\n- Reminder (rtn_123abc): paused (reminder_cancelled)" },
    { id: "csrid_posted_3", ...briefEntry },
    { id: "csrid_posted_4", role: "system", kind: "reminder", message: "morning_brief:sample:2030-02-02", created: "not-a-date",
      text: "**Morning Brief (2030-02-02)**\n\n**Routine alerts (6)**\n" +
        Array.from({ length: 5 }, (_, i) => `- Reminder (rtn_${i}): paused (reminder_cancelled)\n`).join("") + "- … and 1 more" },
    { ...briefEntry, id: "csrid_posted_5", message: "morning_brief:sample:2030-02-03", role: "agent", text: "Untrusted brief text" },
  ];
  await React.act(async () => { await memberThreadStore("sess_direct_reminder:user_member").refresh(); });
  assert(receipt.textContent?.includes("Posting"), "a receipt does not claim a posting reminder has settled");
  await React.act(async () => { await postingRechecked; });
  await waitForDom(() => assert(receipt.textContent?.includes("Posted in Home"), "posted reminder appears"), 2000);
  assert(receipt.textContent?.includes("Posted in Home"), "the open scheduling receipt refreshes when the delivered occurrence arrives");
  const posted = host.querySelector('[data-card-kind="reminder-delivery"]');
  if (!posted) throw new Error("a private posted occurrence gets the delivery card");
  assert(posted.textContent?.includes(directReminder.reminder_text), "the posted occurrence contains the reminder text");
  assert(host.querySelectorAll('[data-card-kind="reminder-delivery"]').length === 1, "a brief is never a repeatable reminder");
  const briefs = host.querySelectorAll('[data-card-kind="morning-brief"]');
  const oldBrief = briefs[0], brief = briefs[1], truncated = briefs[2];
  assert(oldBrief?.querySelector("time")?.textContent === "2030-01-31" &&
    truncated?.querySelector("time")?.textContent === "2030-02-02",
    "historical briefs retain their original local dates when delivery timestamps are missing or invalid");
  assert(truncated?.textContent?.includes("1 more not shown") && !truncated.textContent.includes("reminder_cancelled"),
    "an omitted alert is not assumed cancelled even when every printed reminder was cancelled");
  assert(briefs.length === 3 && host.textContent?.includes("Untrusted brief text"),
    "an agent reminder carrying a brief payload remains text-only");
  assert(oldBrief?.textContent?.includes("Fix cancelled reminders") && !oldBrief.textContent.includes("reminder_cancelled"),
    "old briefs preserve ticket titles without presenting cancelled routines as failures");
  assert(brief?.textContent?.includes("Start with project file storage") &&
    brief.querySelectorAll(".morningbrief-rows button").length === 3 && !brief.textContent.includes("OPS-263"),
    "a private brief shows its recommendation and three priority tickets before expansion");
  const more = brief.querySelector<HTMLButtonElement>(".morningbrief-more");
  assert(more, "the rest of the brief can be opened inline");
  await React.act(async () => { more.click(); });
  const fourth = brief.querySelectorAll<HTMLButtonElement>(".morningbrief-rows button")[3];
  assert(fourth?.textContent?.includes("OPS-263"), "expansion reveals the fourth ticket");
  await React.act(async () => { fourth.click(); });
  assert(memberCanvas().open && memberCanvas().tabs.some((tab) => tab.issue?.issue === "OPS-263"),
    "the expanded ticket opens in the Home issue canvas");
  await React.act(async () => { more.click(); clearMemberCanvas(); });
  assert(!brief.textContent.includes("OPS-263"), "the extra row collapses again");
  const repeatOnEditedDay = async (card: Element) => {
    await reminderButton("Set another reminder", card);
    const trigger = card.querySelector<HTMLButtonElement>("button[aria-haspopup='dialog']");
    if (!trigger) throw new Error("expected the repeat calendar");
    await React.act(async () => { trigger.click(); });
    const day = document.querySelector<HTMLButtonElement>('[data-date="2030-01-30"]');
    if (!day || day.disabled) throw new Error("the edited repeat day must remain selectable for reconciliation");
    await React.act(async () => { day.click(); });
    await reminderButton("Repeat reminder", card);
    // The repeat key is hashed asynchronously, outside React's click transaction.
    await waitForDom(() => assert(
      card.querySelector('[data-reminder-controls] > p:is([role="alert"], [role="status"])'),
      "repeat reminder reports a refusal, validation error or scheduling outcome",
    ), 2000);
  };
  loseRepeatReply = true;
  await repeatOnEditedDay(posted);
  assert(posted?.textContent?.includes("connection lost after scheduling"), "a lost response does not claim a new reminder was confirmed");
  await React.act(async () => { directRoot.unmount(); });
  loseRepeatReply = false;
  repeatSettled = "cancelled";
  const beforeDue = now;
  now = scheduledFixture.one_time.reminder.next_due_at * 1000 + 60_000;
  const reloadedRoot = await mountReminderChat("sess_posted_reloaded:user_member");
  const reloaded = host.querySelector('[data-card-kind="reminder-delivery"]');
  if (!reloaded) throw new Error("expected the posted reminder after reloading");
  await repeatOnEditedDay(reloaded);
  assert(reloaded.textContent?.includes("The previous reminder request is no longer scheduled.") && reloaded.textContent.includes("Posted in Home"),
    "reconciliation reports the saved outcome and does not claim a cancelled repeat was newly scheduled");
  assert(scheduledRepeatIds.size === 1, "retrying the same repeat after leaving Home does not create a duplicate");
  await repeatOnEditedDay(reloaded);
  assert(reloaded.textContent?.includes("Choose a future date and time.") && scheduledRepeatIds.size === 1,
    "a past day cannot start a new repeat once the stored request has been reconciled");
  await reminderButton("Back", reloaded);
  now = beforeDue;
  await repeatOnEditedDay(reloaded);
  assert(Number(scheduledRepeatIds.size) === 2 && reloaded.textContent?.includes("A new reminder was scheduled."),
    "a new explicit repeat can schedule the same text and trigger once the previous request is reconciled");
  await reminderButton("Set another reminder", reloaded);
  assert(reloaded.querySelector("textarea") !== null, "a delivered reminder can be repeated while Home is writable");
  await React.act(async () => { reloadedRoot.render(reminderChat("sess_posted_reloaded:user_member", true)); });
  const readOnlyDelivery = host.querySelector('[data-card-kind="reminder-delivery"]');
  assert(readOnlyDelivery?.textContent?.includes(directReminder.reminder_text) && !readOnlyDelivery.querySelector("form, button"),
    "switching to read-only keeps the delivery but withdraws loaded repeat controls");
  await React.act(async () => { reloadedRoot.render(reminderChat("sess_posted_reloaded:user_member")); });
  const restoredDelivery = host.querySelector('[data-card-kind="reminder-delivery"]');
  assert(restoredDelivery?.textContent?.includes("Set another reminder") && !restoredDelivery.querySelector("textarea"),
    "restoring private Home access does not reopen an old repeat draft");
  await React.act(async () => { reloadedRoot.unmount(); });

  directReminder = { ...directReminder, reminder_state: "scheduled", next_due_at: Math.floor(now / 1000) - 1 };
  conversationId = "tc_member_missed_reminder";
  historyEntries = historyEntries.filter((entry) => entry.kind !== "reminder");
  const missedRoot = await mountReminderChat("sess_missed_reminder:user_member");
  const overdue = host.querySelector("[data-reminder-receipt]");
  if (!overdue) throw new Error("expected the overdue receipt");
  await reminderButton("Edit", overdue);
  const interrupted = overdue.querySelector("textarea");
  if (!interrupted) throw new Error("expected the overdue editor");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(interrupted, "Resume after the missed occurrence");
    interrupted.dispatchEvent(new win.Event("input", { bubbles: true }));
  });
  directReminder = { ...directReminder, reminder_state: "posting" };
  await returnToChat(document);
  assert(overdue.querySelector<HTMLButtonElement>("button[type=submit]")?.disabled && overdue.textContent?.includes("Posting"),
    "posting keeps the editor locked until Check status resolves the occurrence");
  directReminder = { ...directReminder, reminder_state: "missed" };
  await reminderButton("Check status", overdue);
  assert(overdue.textContent?.includes("Missed") && !overdue.querySelector('[aria-label="Cancel reminder"]'),
    "an overdue reminder can report a missed occurrence without a delivery entry");
  await reminderButton("Set another reminder", overdue);
  assert(overdue.querySelector("textarea")?.value === "Resume after the missed occurrence" &&
    overdue.querySelector("button[type=submit]")?.textContent?.includes("Repeat reminder"),
    "explicit Repeat reuses the interrupted draft without offering a stale Edit");
  await React.act(async () => { missedRoot.unmount(); });
  Date.now = originalNow;
  resetPrivateSession();
  console.log("memberComposerUnify checks passed");
}

main().catch((error) => {
  console.error(error);
  throw error;
});
