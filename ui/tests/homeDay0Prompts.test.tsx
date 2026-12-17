export {};
/**
 * CAD-2726 / CAD-3208: Day-0 starter prompts appear on empty workspaces (even alongside
 * AssistantBootstrapCard), send immediately on 1 click, fall back to composer prefill on
 * failure, and revert to operational prompts once projects or agents exist.
 */
import { streamFixture } from "./streamFixture";
import { assertCondition as assert, installHostedDom, waitForDom } from "./hostedDom.fixture";
import type * as ReactModule from "react";
import type * as ReactDOM from "react-dom/client";
import type * as HomeModule from "../src/features/home/Home";
import type * as Locale from "../src/lib/locale";
import type * as Stores from "../src/lib/resources";
import type * as WhatsappSettings from "../src/features/workspace-apps/whatsappSettings";
import type * as HomeWaPair from "../src/features/home/HomeWhatsAppPairCard";

declare function require<T>(name: string): T;

installHostedDom("https://acme.cadencecloud.app/", { stubMarkdown: true });

const React = require<typeof ReactModule>("react");
const { createRoot } = require<typeof ReactDOM>("react-dom/client");
const Home = require<typeof HomeModule>("../src/features/home/Home").default;
const { LocaleProvider } = require<typeof Locale>("../src/lib/locale");
const { resources } = require<typeof Stores>("../src/lib/resources");
const { parseLinkedSnapshot } = require<typeof WhatsappSettings>(
  "../src/features/workspace-apps/whatsappSettings",
);
const HomeWhatsAppPairCard = require<typeof HomeWaPair>(
  "../src/features/home/HomeWhatsAppPairCard",
).default;

const identity = { name: null, tone: null, look: "robot", revision: "fixture" };
const personalIdentity = { name: null, tone: null, look: "robot", revision: 0 };
const masterPayload = {
  alias: "master",
  identity,
  provider: "fixture",
  endpoint_kind: "fixture",
  live: true,
  turn: null,
  queue: [],
};
const personalMasterPayload = {
  alias: "master",
  identity,
  actor_identity: {
    scope: "personal",
    conversation_id: "conv-day0",
    identity: personalIdentity,
  },
  provider: "cadence",
  endpoint_kind: "durable_object",
  live: true,
  turn: null,
  queue: [],
};
let activeMasterPayload: typeof masterPayload | typeof personalMasterPayload = masterPayload;
const sentMessages: Array<{ text: string; message: string; conversation?: string }> = [];
let nextSendShouldFail = false;
let mockWaOnboarding = false;
const pairCodePhones: string[] = [];
let masterUnavailable = false;

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), { status, headers: { "Content-Type": "application/json" } });

globalThis.fetch = async (input, init) => {
  const url = new URL(String(input), "https://acme.cadencecloud.app");
  if (url.pathname.endsWith("/stream")) return streamFixture(url.href, activeMasterPayload as never, init?.signal);
  if (url.pathname === "/api/threads/master") {
    const threadId =
      "actor_identity" in activeMasterPayload
        ? activeMasterPayload.actor_identity.conversation_id
        : "home-thread";
    return json({ thread: { id: threadId, alias: "master" }, entries: [], more_before: false });
  }
  if (url.pathname === "/api/threads/master/messages" && init?.method === "POST") {
    if (nextSendShouldFail) {
      nextSendShouldFail = false;
      return json({ error: "temporary_error" }, 500);
    }
    const body = JSON.parse(String(init.body ?? "{}")) as {
      text: string;
      message: string;
      conversation?: string;
    };
    sentMessages.push(body);
    return json({ ok: true, seq: sentMessages.length, message: body.message });
  }
  if (url.pathname === "/api/master/state") return masterUnavailable ? json({}, 503) : json(activeMasterPayload);
  if (url.pathname === "/api/member-assistant/state") {
    return json({
      assistant: {
        identity: personalIdentity,
        bootstrap_state: "pending",
        conversation: "conv-day0",
        alias: "assistant",
      },
    });
  }
  if (url.pathname === "/api/agents") {
    return json({ daemon: "reachable", agents: [{ alias: "master", state: "running" }], profiles: [], totals: null });
  }
  if (url.pathname === "/api/meta") return json({ operator: true, read_only: false, hosted: true });
  if (mockWaOnboarding && url.pathname === "/api/whatsapp-onboarding/linked") {
    return json({
      viewer_role: "owner",
      linked: { available: true, granted: true, state: "idle", connected: false, qr: null },
    });
  }
  if (mockWaOnboarding && url.pathname === "/api/whatsapp-onboarding/linked/pair-code") {
    const body = JSON.parse(String(init?.body ?? "{}")) as { phone_number?: string };
    pairCodePhones.push(body.phone_number ?? "");
    return json({
      linked: {
        available: true,
        granted: true,
        state: "pairing",
        connected: false,
        qr: "WA_QR_INLINE",
        pairing_code: "K4M9-2X7P",
        pairing_code_updated_at: 1_700_000_000_000,
      },
    });
  }
  return json({});
};

async function main(): Promise<void> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);

  await React.act(async () => {
    resources.agents.write(() => ({
      daemon: "reachable",
      agents: [{ alias: "master", state: "running" }],
      profiles: [],
      totals: null,
    }) as never);
  });

  // 1. workspaceEmpty = true -> Day-0 prompts
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(Home, {
          readOnly: false,
          hosted: true,
          overview: resources.overview.get(),
          onOpenIssue: () => undefined,
          onOpenDecision: () => undefined,
          permissionsHref: "/settings/permissions",
          resolveAppPath: () => null,
          workspaceEmpty: true,
        }),
      ),
    );
  });
  await waitForDom(
    React.act,
    host,
    () =>
      host.querySelector('[data-day0-welcome]') !== null &&
      (host.querySelector('[data-empty="thread"]')?.textContent ?? "").includes(
        "Extract HK supplier invoice & ledger entry",
      ),
    "Day-0 interactive action cards on empty workspace",
  );

  const day0Text = host.querySelector('[data-empty="thread"]')?.textContent ?? "";
  assert(
    !day0Text.includes("What is every agent working on right now, and is anything stuck?"),
    "omits active-team prompt when workspace is empty",
  );

  // 1b. ?role=bookkeeper highlights the invoice action card
  window.history.replaceState({}, "", "/?role=bookkeeper");
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(Home, {
          readOnly: false,
          hosted: true,
          overview: resources.overview.get(),
          onOpenIssue: () => undefined,
          onOpenDecision: () => undefined,
          permissionsHref: "/settings/permissions",
          resolveAppPath: () => null,
          workspaceEmpty: true,
        }),
      ),
    );
  });
  assert(
    host.querySelector('[data-action-id="invoice"][data-recommended="true"]') !== null,
    "highlights invoice action card when ?role=bookkeeper",
  );
  window.history.replaceState({}, "", "/");

  // 2. Clicking a Day-0 starter button immediately sends via POST /api/threads/master/messages
  const firstBtn = host.querySelector<HTMLButtonElement>('[data-empty="thread"] button');
  assert(firstBtn !== null, "first Day-0 starter button exists");
  await React.act(async () => {
    firstBtn.click();
  });
  await waitForDom(
    React.act,
    host,
    () => sentMessages.length === 1,
    "1-click starter prompt sends immediately",
  );
  assert(
    sentMessages[0]!.text ===
      "Paste a customer WhatsApp inquiry and draft a polished bilingual reply.",
    `expected first Day-0 prompt to send directly, got ${sentMessages[0]?.text}`,
  );

  // 3. When send fails, starter prompt falls back to composer draft without crashing
  // Clear optimistic thread entry first so empty state stays visible
  await React.act(async () => {
    resources.masterThread.write(() => ({
      conversation: "home-thread",
      entries: [],
      pending: [],
      moreBefore: false,
      missing: false,
    }) as never);
  });
  nextSendShouldFail = true;
  await waitForDom(
    React.act,
    host,
    () => host.querySelector<HTMLButtonElement>('[data-empty="thread"] button') !== null,
    "Day-0 buttons visible again for failure fallback test",
  );
  const fallbackBtn = host.querySelector<HTMLButtonElement>('[data-empty="thread"] button');
  assert(fallbackBtn !== null, "Day-0 button exists for failure fallback test");
  await React.act(async () => {
    fallbackBtn.click();
  });
  await waitForDom(
    React.act,
    host,
    () =>
      host.querySelector('[data-empty="thread"]') !== null &&
      (host.querySelector<HTMLTextAreaElement>("textarea")?.value ?? "").includes("WhatsApp inquiry"),
    "failed 1-click send discards pending bubble and falls back to seeding composer draft",
  );

  // 4. First-run empty Home renders AssistantBootstrapCard ABOVE compact starter prompts
  activeMasterPayload = personalMasterPayload;
  await React.act(async () => {
    resources.masterThread.write(() => ({
      conversation: "conv-day0",
      entries: [],
      pending: [],
      moreBefore: false,
      missing: false,
    }) as never);
    await resources.masterState.refresh();
  });
  await waitForDom(
    React.act,
    host,
    () =>
      host.querySelector('[data-assistant-bootstrap="pending"]') !== null &&
      host.querySelector('[data-empty="thread"]') !== null,
    "compact starter prompts render below AssistantBootstrapCard on first-run empty Home",
  );
  assert(
    (host.querySelector('[data-empty="thread"]')?.textContent ?? "").includes(
      "Or jump straight in — tap any prompt to start:",
    ),
    "uses compact copy alongside AssistantBootstrapCard",
  );
  const examplesEl = host.querySelector('[data-empty="thread"]')!;
  const bootstrapEl = host.querySelector('[data-assistant-bootstrap="pending"]')!;
  assert(
    (bootstrapEl.compareDocumentPosition(examplesEl) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0,
    "AssistantBootstrapCard appears before compact starter prompts on first-run empty Home",
  );

  // 5. workspaceEmpty = false -> standard operational prompts
  activeMasterPayload = masterPayload;
  await React.act(async () => {
    await resources.masterState.refresh();
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(Home, {
          readOnly: false,
          hosted: true,
          overview: resources.overview.get(),
          onOpenIssue: () => undefined,
          onOpenDecision: () => undefined,
          permissionsHref: "/settings/permissions",
          resolveAppPath: () => null,
          workspaceEmpty: false,
        }),
      ),
    );
  });
  await waitForDom(
    React.act,
    host,
    () =>
      (host.querySelector('[data-empty="thread"]')?.textContent ?? "").includes(
        "What is every agent working on right now, and is anything stuck?",
      ),
    "operational prompts on populated workspace",
  );

  // A failed first send has no stored thread. Its retry belongs to the
  // original Home even if the master state recovers after the empty tail.
  const retry = { message: "first", text: "Retry my first send", conversation: "conv-day0", at: 1, state: "failed" as const };
  for (const id of ["conv-day0", "conv-other"]) {
    masterUnavailable = true;
    await React.act(async () => {
      await resources.masterState.refresh();
      resources.masterThread.write(() => ({ exists: false, entries: [], pending: [retry] }));
    });
    assert(!host.querySelector('[data-pending="failed"]'), "no retry on an unresolved Home");
    masterUnavailable = false;
    activeMasterPayload = {
      ...personalMasterPayload,
      actor_identity: { ...personalMasterPayload.actor_identity, conversation_id: id },
    };
    await React.act(async () => { await resources.masterState.refresh(); });
    assert(Boolean(host.querySelector('[data-pending="failed"]')?.textContent?.includes(retry.text)) === (id === retry.conversation),
      "only a matching recovered Home can show the failed first send");
  }

  // 6. parseLinkedSnapshot keeps owner pairing_code during pairing and redacts it for members
  const ownerPairing = parseLinkedSnapshot(
    {
      available: true,
      granted: true,
      state: "pairing",
      connected: false,
      qr: "QR_DATA",
      pairing_code: "K4M9-2X7P",
      pairing_code_updated_at: 1_700_000_000_000,
    },
    "owner",
  );
  assert(
    ownerPairing.available && ownerPairing.pairing_code === "K4M9-2X7P",
    "owner receives pairing_code while pairing",
  );
  const memberPairing = parseLinkedSnapshot(
    {
      available: true,
      granted: true,
      state: "pairing",
      connected: false,
      qr: "QR_DATA",
      pairing_code: "K4M9-2X7P",
      pairing_code_updated_at: 1_700_000_000_000,
    },
    "member",
  );
  assert(
    memberPairing.available && !("pairing_code" in memberPairing) && memberPairing.qr === null,
    "member snapshot redacts qr and pairing_code",
  );

  // 7. HomeWhatsAppPairCard renders for granted owner and submits 8-digit phone pairing code request
  mockWaOnboarding = true;
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(HomeWhatsAppPairCard, { defaultOpen: true }),
      ),
    );
  });
  await waitForDom(
    React.act,
    host,
    () => host.querySelector('[data-day0-wa-pair="true"] form input[type="tel"]') !== null,
    "HomeWhatsAppPairCard renders inline phone pairing input",
  );
  const waForm = host.querySelector('[data-day0-wa-pair="true"] form')!;
  await React.act(async () => {
    waForm.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
  });
  await waitForDom(
    React.act,
    host,
    () => (host.querySelector(".day0-wa-code")?.textContent ?? "") === "K4M9-2X7P",
    "HomeWhatsAppPairCard renders 8-digit pairing code after submission",
  );
  assert(pairCodePhones.length === 1, "submitted 1 pair-code request");

  // 8. HomeWhatsAppPairCard renders outside [data-empty="thread"], above starter cards,
  //    remains visible during pending personal bootstrap, and opens above AssistantBootstrapCard for ?role=whatsapp-cs
  const renderFreshHome = async (
    payload: typeof masterPayload | typeof personalMasterPayload,
    urlPath: string,
  ) => {
    window.history.replaceState({}, "", urlPath);
    activeMasterPayload = payload;
    await React.act(async () => {
      root.render(React.createElement("div"));
    });
    await React.act(async () => {
      resources.masterThread.write(() => ({
        conversation: payload === personalMasterPayload ? "conv-day0" : "home-thread",
        entries: [],
        pending: [],
        moreBefore: false,
        missing: false,
      }) as never);
      await resources.masterState.refresh();
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(Home, {
            readOnly: false,
            hosted: true,
            overview: resources.overview.get(),
            onOpenIssue: () => undefined,
            onOpenDecision: () => undefined,
            permissionsHref: "/settings/permissions",
            resolveAppPath: () => null,
            workspaceEmpty: true,
          }),
        ),
      );
    });
  };

  // 8a. workspaceEmpty = true, bootstrapCardIdentity === null -> card is outside and before [data-empty="thread"]
  await renderFreshHome(masterPayload, "/");
  await waitForDom(
    React.act,
    host,
    () =>
      host.querySelector('[data-day0-wa-pair="true"]') !== null &&
      host.querySelector('[data-day0-welcome]') !== null,
    "HomeWhatsAppPairCard renders alongside Day0WelcomeCard",
  );
  const waPairAfterReset = host.querySelector('[data-day0-wa-pair="true"]')!;
  const welcomeSection = host.querySelector('[data-empty="thread"]')!;
  assert(
    !welcomeSection.contains(waPairAfterReset),
    "HomeWhatsAppPairCard sits outside [data-empty=\"thread\"]",
  );
  assert(
    (waPairAfterReset.compareDocumentPosition(welcomeSection) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0,
    "HomeWhatsAppPairCard renders before [data-empty=\"thread\"] so mobile users see it above the fold",
  );
  assert(
    host.querySelector<HTMLButtonElement>('[data-empty="thread"] button')?.dataset.actionId === "whatsapp",
    "first [data-empty=\"thread\"] button remains the starter action card",
  );

  // 8b. First-run personal bootstrap pending -> HomeWhatsAppPairCard still renders (below AssistantBootstrapCard by default)
  await renderFreshHome(personalMasterPayload, "/");
  await waitForDom(
    React.act,
    host,
    () =>
      host.querySelector('[data-assistant-bootstrap="pending"]') !== null &&
      host.querySelector('[data-day0-wa-pair="true"]') !== null &&
      host.querySelector('[data-empty="thread"]') !== null,
    "HomeWhatsAppPairCard renders even when personal bootstrap card is pending",
  );
  const bootPending = host.querySelector('[data-assistant-bootstrap="pending"]')!;
  const waDuringBoot = host.querySelector('[data-day0-wa-pair="true"]')!;
  const examplesDuringBoot = host.querySelector('[data-empty="thread"]')!;
  assert(
    (bootPending.compareDocumentPosition(waDuringBoot) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0 &&
      (waDuringBoot.compareDocumentPosition(examplesDuringBoot) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0,
    "Default route places HomeWhatsAppPairCard between AssistantBootstrapCard and .chat-empty",
  );
  assert(
    host.querySelector('[data-day0-wa-pair="true"] form input[type="tel"]') === null,
    "HomeWhatsAppPairCard starts collapsed when ?role is not whatsapp-cs",
  );

  // 8c. ?role=whatsapp-cs during pending bootstrap -> HomeWhatsAppPairCard renders expanded ABOVE AssistantBootstrapCard
  await renderFreshHome(personalMasterPayload, "/?role=whatsapp-cs");
  await waitForDom(
    React.act,
    host,
    () =>
      host.querySelector('[data-day0-wa-pair="true"] form input[type="tel"]') !== null &&
      host.querySelector('[data-assistant-bootstrap="pending"]') !== null,
    "?role=whatsapp-cs expands HomeWhatsAppPairCard on initial render alongside AssistantBootstrapCard",
  );
  const waCsCard = host.querySelector('[data-day0-wa-pair="true"]')!;
  const bootCsCard = host.querySelector('[data-assistant-bootstrap="pending"]')!;
  assert(
    (waCsCard.compareDocumentPosition(bootCsCard) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0,
    "?role=whatsapp-cs places expanded HomeWhatsAppPairCard above AssistantBootstrapCard",
  );
  window.history.replaceState({}, "", "/");
  mockWaOnboarding = false;

  await React.act(async () => root.unmount());
  host.remove();
  console.log("homeDay0Prompts checks passed");
}

declare const process: { exit: (code?: number) => void };
main().then(
  () => process.exit(0),
  (e) => {
    console.error(e);
    process.exit(1);
  },
);
