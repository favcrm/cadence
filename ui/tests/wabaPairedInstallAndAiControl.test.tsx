import { Window } from "happy-dom";

const win = new Window({ url: "http://127.0.0.1/apps/catalog/waba" });
const winProto = win.HTMLDialogElement?.prototype as
  | { showModal?: () => void; close?: () => void }
  | undefined;
if (winProto) {
  winProto.showModal = function (this: { open: boolean }) {
    this.open = true;
  };
  winProto.close = function (this: { open: boolean }) {
    this.open = false;
  };
}

const domProps = [
  "window",
  "document",
  "Element",
  "HTMLElement",
  "HTMLInputElement",
  "HTMLSelectElement",
  "HTMLTextAreaElement",
  "HTMLDialogElement",
  "SVGElement",
  "Node",
  "Event",
  "MouseEvent",
  "KeyboardEvent",
  "CustomEvent",
  "MutationObserver",
  "location",
  "history",
  "sessionStorage",
] as const;

const prevDescriptors = new Map<string, PropertyDescriptor | undefined>();
for (const name of domProps) {
  prevDescriptors.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
  Object.defineProperty(globalThis, name, {
    value: name === "window" ? win : Reflect.get(win, name),
    configurable: true,
    writable: true,
  });
}
const prevCrypto = Object.getOwnPropertyDescriptor(globalThis, "crypto");
Object.defineProperty(globalThis, "crypto", {
  value: require("crypto").webcrypto,
  configurable: true,
});
const prevActEnv = Object.getOwnPropertyDescriptor(globalThis, "IS_REACT_ACT_ENVIRONMENT");
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", {
  value: true,
  configurable: true,
  writable: true,
});

import React from "react";
import { createRoot } from "react-dom/client";
import { NavigationProvider, type NavigationAdapter } from "../screen-ui/src/navigation";
import ReleasePanel from "../src/features/explorer/releasePanel";
import type { PublicApp, PublicRelease, PublicVersions } from "../src/features/explorer/publicDirectory";
import WhatsAppAiControlSection from "../src/features/workspace-apps/WhatsAppAiControlSection";
import { LocaleProvider, translateUiText } from "../src/lib/locale";
import { allowPrivateReads, resetPrivateSession } from "../src/lib/privateSession";

declare function require(name: string): any;
declare const process: { exit(code?: number): never };

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`wabaPairedInstallAndAiControl: ${msg}`);
}

function assertEq<T>(actual: T, expected: T, msg: string): void {
  if (actual !== expected) {
    throw new Error(`wabaPairedInstallAndAiControl: ${msg} (expected ${String(expected)}, got ${String(actual)})`);
  }
}

async function flushUi(ticks = 8): Promise<void> {
  for (let i = 0; i < ticks; i += 1) {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

async function testReleasePanelGenericPostInstallPair(): Promise<void> {
  const digest = `sha256:${"cd".repeat(32)}`;
  const navAdapter: NavigationAdapter = {
    navigate: () => undefined,
    href: (href) => href,
    modifiedClicks: "browser",
  };

  const rolesList = [
    {
      id: "whatsapp-cs",
      category: "support",
      title: "WhatsApp AI 客服專員",
      look: "whatsapp-cs",
      team_role: "worker",
      kind: "apps",
      job: "Handle WhatsApp customer chats",
      does: ["Reply to customer inquiries"],
      skills: [],
      tools: [],
      first_tasks: [],
      instructions: "Handle WhatsApp CS.",
      recommended_apps: [{ app_key: "waba", access: "draft", default_bind: true }],
    },
    {
      id: "bookkeeper",
      category: "finance",
      title: "Bookkeeper",
      look: "finance",
      team_role: "worker",
      kind: "apps",
      job: "Track invoices and bookkeeping",
      does: ["Reconcile accounting entries"],
      skills: [],
      tools: [],
      first_tasks: [],
      instructions: "Handle accounting.",
      recommended_apps: [{ app_key: "accounting", access: "draft", default_bind: true }],
    },
  ];

  const tracker = {
    activeAppKey: "waba" as "waba" | "accounting",
    uploadBody: null as Record<string, unknown> | null,
    createCalls: 0,
    createBody: null as Record<string, unknown> | null,
    bindCalls: 0,
    bindBody: null as Record<string, unknown> | null,
    failFirstBind: false,
    alreadyBoundOnClick: null as { id: string; name: string } | null,
    existingProfiles: [] as Array<{ id: string; name: string; status: "active"; catalogue: string | null }>,
    boundAgent: null as { profile_id: string; profile_revision: number; profile: { id: string; name: string; revision: number; status: "active" } } | null,
  };

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();

    if (url.endsWith("/api/app-installations/upload/check") && method === "POST") {
      return jsonResponse({
        schema: 1,
        name: tracker.activeAppKey,
        version: "0.9.0",
        digest,
        files: ["app.md"],
        committed: false,
        notes: ["No secrets detected."],
        secret_warnings: [],
        catalogue: { id: tracker.activeAppKey, version: "0.9.0", digest },
        access_diff: { connections: { added: [], removed: [] }, capabilities: {} },
        compatibility: { schema: 1, declared: true, ok: true, compatible: true, checks: [] },
      });
    }
    if (url.endsWith("/api/app-installations/upload") && method === "POST") {
      tracker.uploadBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      return jsonResponse(
        {
          committed: true,
          install_id: `install_${tracker.activeAppKey}`,
          name: tracker.activeAppKey,
          title: tracker.activeAppKey === "waba" ? "WhatsApp Business" : "Accounting",
          version: "0.9.0",
          summary: `${tracker.activeAppKey} app`,
          digest,
          catalog_generation: "gen-1",
          storage_kind: "workspace",
          project_link: null,
          approved: true,
          executable: true,
          approval: { state: "approved" },
          guide: "",
          files: ["app.md"],
          capabilities: {},
          connection_slots: [],
          catalogue: { id: tracker.activeAppKey, version: "0.9.0", digest },
        },
        201,
      );
    }
    const instGetMatch = url.match(/\/api\/app-installations\/install_([^/]+)$/);
    if (instGetMatch && method === "GET") {
      const key = instGetMatch[1];
      return jsonResponse({
        install_id: `install_${key}`,
        name: key,
        title: key === "waba" ? "WhatsApp Business" : "Accounting",
        version: "0.9.0",
        summary: `${key} app`,
        digest,
        catalog_generation: "gen-1",
        storage_kind: "workspace",
        project_link: null,
        approved: true,
        executable: true,
        approval: { state: "approved" },
        guide: "",
        files: ["app.md"],
        capabilities: {},
        connection_slots: [],
        catalogue: { id: key, version: "0.9.0", digest },
      });
    }
    if (url.endsWith("/api/agent-roles") && method === "GET") {
      return jsonResponse({ categories: [], roles: rolesList });
    }
    if (url.endsWith("/api/agent-profiles") && method === "GET") {
      return jsonResponse({ profiles: tracker.existingProfiles });
    }
    if (url.endsWith("/api/agents") && method === "GET") {
      return jsonResponse({ agents: [], profiles: [] });
    }
    if (url.endsWith("/api/agent-profiles") && method === "POST") {
      tracker.createCalls += 1;
      tracker.createBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      const cat = String(tracker.createBody.catalogue ?? "whatsapp-cs");
      const alias = String(tracker.createBody.alias ?? `${cat}-1`);
      const id = `prof_${cat}`;
      return jsonResponse(
        {
          profile: {
            id,
            alias,
            catalogue: cat,
            model: "inherit",
            role: cat,
            runtimes: [],
            team_role: "worker",
          },
        },
        201,
      );
    }
    const agentMatch = url.match(/\/api\/app-installations\/install_([^/]+)\/agent$/);
    if (agentMatch && method === "GET") {
      const current = tracker.boundAgent ?? (tracker.alreadyBoundOnClick && tracker.createCalls === 0
        ? null
        : tracker.alreadyBoundOnClick
          ? {
              profile_id: tracker.alreadyBoundOnClick.id,
              profile_revision: 1,
              profile: { id: tracker.alreadyBoundOnClick.id, name: tracker.alreadyBoundOnClick.name, revision: 1, status: "active" as const },
            }
          : null);
      return jsonResponse({
        install_id: `install_${agentMatch[1]}`,
        digest,
        revision: current ? 1 : 0,
        stale: false,
        agent: current,
      });
    }
    if (agentMatch && method === "POST") {
      if (tracker.failFirstBind) {
        tracker.failFirstBind = false;
        return jsonResponse({ code: "temporary_error", error: "Agent binding busy" }, 503);
      }
      tracker.bindCalls += 1;
      tracker.bindBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      const pid = String(tracker.bindBody.profile_id ?? "");
      tracker.boundAgent = {
        profile_id: pid,
        profile_revision: 1,
        profile: {
          id: pid,
          name: tracker.existingProfiles.find((p) => p.id === pid)?.name ?? "whatsapp-cs-1",
          revision: 1,
          status: "active",
        },
      };
      return jsonResponse({
        install_id: `install_${agentMatch[1]}`,
        digest,
        revision: 1,
        stale: false,
        agent: tracker.boundAgent,
      });
    }
    return jsonResponse({}, 404);
  }) as typeof fetch;

  const makeCatalog = (key: "waba" | "accounting", title: string) => {
    const app: PublicApp = {
      id: key,
      app: key,
      title,
      summary: title,
      version: "0.9.0",
      listing: { publisher: "Cadence" },
      digest,
      installable: true,
    };
    const release: PublicRelease = {
      version: "0.9.0",
      digest,
      installable: true,
      unavailableReason: null,
      release_notes: null,
    };
    const versions: PublicVersions = {
      app_id: key,
      app: key,
      recommended_version: "0.9.0",
      releases: [release],
    };
    return { app, release, versions };
  };

  const container = document.createElement("div");
  document.body.appendChild(container);
  let root = createRoot(container);

  const renderFor = async (key: "waba" | "accounting", title: string) => {
    tracker.activeAppKey = key;
    const { app, release, versions } = makeCatalog(key, title);
    await React.act(async () => {
      root.render(
        <LocaleProvider>
          <NavigationProvider adapter={navAdapter}>
            <ReleasePanel
              app={app}
              release={release}
              versions={versions}
              versionsError={null}
              onRetryVersions={() => undefined}
              install={null}
              installsReady={true}
              installsError={null}
              onRetryInstalls={() => undefined}
              refreshInstalls={async () => []}
              onApplied={() => undefined}
              openHref={null}
              operator={true}
              signedIn={true}
              chooser={null}
              installParamMissing={false}
              onSelectVersion={() => undefined}
            />
          </NavigationProvider>
        </LocaleProvider>,
      );
      await flushUi();
    });
  };

  const buttonWith = (label: string) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.includes(label)) as
      | HTMLButtonElement
      | undefined;

  try {
    // 1. Clean Step 1 (no checkbox), then generic Step 2 PostInstallSpecialistCard for WABA:
    //    Add & Bind @whatsapp-cs-1, plus graceful recovery if binding fails after profile create.
    allowPrivateReads();
    tracker.failFirstBind = true;
    await renderFor("waba", "WhatsApp Business");
    await React.act(async () => {
      buttonWith("Review & install")!.click();
      await flushUi();
    });
    assert(
      container.querySelector('input[type="checkbox"]') === null,
      "Step 1 install review dialog has no inline specialist checkbox",
    );

    await React.act(async () => {
      buttonWith("Install 0.9.0")!.click();
      await flushUi();
    });
    assert(
      tracker.uploadBody !== null && !("provision_agent" in tracker.uploadBody),
      "upload sends exact locator shape without provision_agent",
    );
    assertEq(tracker.createCalls, 0, "fresh install finishes cleanly before pairing step");

    const pairCard = container.querySelector('[data-post-install-pair="install_waba"]');
    assert(pairCard !== null, "renders Post-Install Specialist Card after fresh install");
    const addBindBtn = pairCard.querySelector(
      '[data-pair-action="create-bind"][data-pair-role="whatsapp-cs"]',
    ) as HTMLButtonElement;
    assert(
      addBindBtn?.textContent?.includes("Add & Bind @whatsapp-cs-1") ?? false,
      "offers 1-click Add & Bind @whatsapp-cs-1",
    );

    // First click creates @whatsapp-cs-1 and hits mocked 503 on bind -> preserves created profile and swaps CTA to Bind existing!
    await React.act(async () => {
      addBindBtn.click();
      await flushUi();
    });
    assertEq(tracker.createCalls, 1, "creates whatsapp-cs-1 profile");
    assert(
      pairCard.textContent?.includes("Added @whatsapp-cs-1, but could not bind") ?? false,
      "reports isolated binding failure after profile created",
    );
    const retryBindBtn = pairCard.querySelector(
      '[data-pair-action="bind-existing"][data-pair-role="whatsapp-cs"]',
    ) as HTMLButtonElement;
    assert(
      retryBindBtn?.textContent?.includes("Bind existing @whatsapp-cs-1") ?? false,
      "switches CTA to Bind existing @whatsapp-cs-1 on bind error so retry won't duplicate profile",
    );
    await React.act(async () => {
      retryBindBtn.click();
      await flushUi();
    });
    assertEq(tracker.createCalls, 1, "retry binds without creating duplicate profile");
    assertEq(tracker.bindCalls, 1, "binds created profile");
    assert(pairCard.textContent?.includes("Bound ✓") ?? false, "marks row Bound ✓");

    // 2. Non-WABA app (`accounting`) dynamically matches `bookkeeper` with existing active profile -> Bind existing @finance-lead,
    //    and Skip dismisses cleanly.
    resetPrivateSession();
    allowPrivateReads();
    tracker.uploadBody = null;
    tracker.createCalls = 0;
    tracker.bindCalls = 0;
    tracker.boundAgent = null;
    tracker.existingProfiles = [
      { id: "prof_fin_1", name: "finance-lead", status: "active", catalogue: "bookkeeper" },
    ];
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderFor("accounting", "Accounting");
    await React.act(async () => {
      buttonWith("Review & install")!.click();
      await flushUi();
    });
    await React.act(async () => {
      buttonWith("Install 0.9.0")!.click();
      await flushUi();
    });
    const accCard = container.querySelector('[data-post-install-pair="install_accounting"]');
    assert(accCard !== null, "renders Post-Install Specialist Card generically for accounting app");
    const bindExistingBtn = accCard.querySelector(
      '[data-pair-action="bind-existing"][data-pair-role="bookkeeper"]',
    ) as HTMLButtonElement;
    assert(
      bindExistingBtn?.textContent?.includes("Bind existing @finance-lead") ?? false,
      "offers Bind existing @finance-lead for matching role",
    );

    const skipBtn = accCard.querySelector('[data-pair-skip="true"]') as HTMLButtonElement;
    assert(skipBtn !== null, "shows Skip — use without AI specialist option");
    await React.act(async () => {
      skipBtn.click();
      await flushUi(3);
    });
    assert(
      container.querySelector('[data-pair-dismissed="true"]')?.textContent?.includes("Human-only mode") ??
        false,
      "Skip shows Human-only mode confirmation without binding",
    );
    assertEq(tracker.bindCalls, 0, "Skip leaves app unbound");

    // 3. When an active agent was already bound between open and click, reports current.agent.name.
    resetPrivateSession();
    allowPrivateReads();
    tracker.boundAgent = null;
    tracker.createCalls = 0;
    tracker.bindCalls = 0;
    tracker.existingProfiles = [];
    tracker.alreadyBoundOnClick = { id: "prof_other_wa", name: "existing-owner-wa" };
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderFor("waba", "WhatsApp Business");
    await React.act(async () => {
      buttonWith("Review & install")!.click();
      await flushUi();
    });
    await React.act(async () => {
      buttonWith("Install 0.9.0")!.click();
      await flushUi();
    });
    const pairCard3 = container.querySelector('[data-post-install-pair="install_waba"]');
    const addBind3 = pairCard3?.querySelector(
      '[data-pair-action="create-bind"][data-pair-role="whatsapp-cs"]',
    ) as HTMLButtonElement;
    // Simulate another owner binding `existing-owner-wa` right before user clicks Add & Bind:
    tracker.createCalls = 1;
    await React.act(async () => {
      addBind3.click();
      await flushUi();
    });
    assertEq(tracker.bindCalls, 0, "does not overwrite already-bound active agent");
    assert(
      pairCard3?.textContent?.includes("Default AI set to @existing-owner-wa") ?? false,
      "reports current.agent.name when active agent is already bound",
    );
    tracker.alreadyBoundOnClick = null;

    // Check translations for new Step 2 explorer keys
    for (const label of [
      "Binding…",
      "Pair an AI Specialist",
      "Default AI set to @{alias}.",
      "Optionally connect a specialist to handle {title} automatically.",
      "Bind existing @{alias}",
      "Add & Bind @{alias}",
      "Bound ✓",
      "Skip — use without AI specialist",
      "{title} stays in Human-only mode. You can bind an AI specialist anytime in Manage.",
      "Installed package {version} and bound @{alias} as default AI.",
    ]) {
      assert(translateUiText(label, "zh-TW") !== label, `missing zh-TW translation for ${label}`);
    }
  } finally {
    React.act(() => {
      root.unmount();
    });
    container.remove();
  }
}

async function testWhatsAppAiControlAgentStatusAndRefusal(): Promise<void> {
  resetPrivateSession();
  allowPrivateReads();
  const digest = `sha256:${"ef".repeat(32)}`;

  let scenario: "bound" | "unbound_with_profile" | "missing_profile" | "refusal_409" = "bound";
  let boundAgent: { profile_id: string; profile_revision: number; profile: { id: string; name: string; revision: number; status: "active" } } | null = {
    profile_id: "prof_wa_1",
    profile_revision: 1,
    profile: { id: "prof_wa_1", name: "whatsapp-cs-1", revision: 1, status: "active" },
  };
  let revision = 1;
  let profiles: Array<{ id: string; name: string; status: "active"; catalogue: string | null }> = [
    { id: "prof_wa_1", name: "whatsapp-cs-1", status: "active", catalogue: "whatsapp-cs" },
  ];
  let setAgentCalls = 0;

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();

    if (url.endsWith("/api/app-installations/inst_waba/agent") && method === "GET") {
      return jsonResponse({
        install_id: "inst_waba",
        digest,
        revision,
        stale: false,
        agent: boundAgent,
      });
    }
    if (url.endsWith("/api/app-installations/inst_waba/agent") && method === "POST") {
      setAgentCalls += 1;
      revision += 1;
      boundAgent = {
        profile_id: "prof_wa_1",
        profile_revision: 1,
        profile: { id: "prof_wa_1", name: "whatsapp-cs-1", revision: 1, status: "active" },
      };
      return jsonResponse({
        install_id: "inst_waba",
        digest,
        revision,
        stale: false,
        agent: boundAgent,
      });
    }
    if (url.endsWith("/api/agent-profiles") && method === "GET") {
      return jsonResponse({ profiles });
    }
    if (url.endsWith("/whatsapp-settings/ai-rules") && method === "GET") {
      return jsonResponse({
        viewer_role: "owner",
        rules: [
          {
            rule_id: "r1",
            scope: "default",
            scope_key: "",
            mode: "auto",
            label: null,
            mention_aliases: [],
            updated_by: "usr_owner",
            updated_at: 1000,
          },
        ],
        pauses: [],
        policy: {
          unknown_fallback: "acknowledge",
          acknowledge_template: "Checking with team.",
          escalation_channel: null,
          updated_by: "usr_owner",
          updated_at: 1000,
        },
        routines:
          scenario === "missing_profile"
            ? []
            : [
                {
                  id: "rt_1",
                  name: "WABA CS Auto Responder",
                  agent_alias: "whatsapp-cs-1",
                  status: "enabled",
                  auto_reply_tool_enabled: true,
                },
              ],
      });
    }
    if (url.endsWith("/whatsapp-settings/ai-rules") && method === "PUT") {
      if (scenario === "refusal_409") {
        return jsonResponse(
          {
            code: "waba_agent_profile_required",
            error: "A dedicated @whatsapp-cs profile is required.",
          },
          409,
        );
      }
      return jsonResponse({
        rule: {
          rule_id: "r1",
          scope: "default",
          scope_key: "",
          mode: "assist",
          label: null,
          mention_aliases: [],
          updated_by: "usr_owner",
          updated_at: 2000,
        },
      });
    }
    return jsonResponse({}, 404);
  }) as typeof fetch;

  const container = document.createElement("div");
  document.body.appendChild(container);
  let root = createRoot(container);

  const renderAi = async () => {
    await React.act(async () => {
      root.render(
        <LocaleProvider>
          <WhatsAppAiControlSection
            installId="inst_waba"
            isOwner={true}
            activeProvider="linked"
            view="ai"
          />
        </LocaleProvider>,
      );
      await flushUi();
    });
  };

  try {
    // 1. Bound specialist shown prominently at top
    await renderAi();
    const boundCard = container.querySelector('[data-waba-agent-status="bound"]');
    assert(
      boundCard !== null &&
        boundCard.textContent?.includes("@whatsapp-cs-1") &&
        boundCard.textContent?.includes("Bound") &&
        container.querySelector('a[href="/apps/manage/inst_waba"]') !== null,
      "renders active bound WABA specialist card at top",
    );

    // 2. Unassigned with existing whatsapp-cs profile -> 1-click Bind button works
    scenario = "unbound_with_profile";
    boundAgent = null;
    revision = 0;
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderAi();
    const unboundCard = container.querySelector('[data-waba-agent-status="unbound"]');
    assert(unboundCard !== null, "renders unassigned card when whatsapp-cs profile exists");
    const bindBtn = [...unboundCard.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Bind @whatsapp-cs-1"),
    ) as HTMLButtonElement | undefined;
    assert(bindBtn !== undefined, "renders 1-click Bind @whatsapp-cs-1 button");
    await React.act(async () => {
      bindBtn.click();
      await flushUi();
    });
    assert(setAgentCalls === 1, "clicking Bind calls setAppAgent");
    assert(
      container.querySelector('[data-waba-agent-status="bound"]') !== null,
      "transitions to bound card after binding",
    );

    // 3. No WABA agent profile exists -> clear empty-state card with 1-click hire CTA, no Personal Assistant setup hero
    scenario = "missing_profile";
    boundAgent = null;
    profiles = [];
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderAi();
    const missingCard = container.querySelector('[data-waba-agent-status="missing"]');
    assert(
      missingCard !== null &&
        missingCard.textContent?.includes("Personal Assistant") &&
        missingCard.querySelector('a[href="/agents?recruit=1&role=whatsapp-cs"]') !== null &&
        !container.textContent?.includes("Start Setup in Chat"),
      "shows empty-state card with 1-click @whatsapp-cs hire link instead of Personal Assistant setup",
    );

    // 4. waba_agent_profile_required refusal handled gracefully on mutation
    scenario = "refusal_409";
    boundAgent = {
      profile_id: "prof_wa_1",
      profile_revision: 1,
      profile: { id: "prof_wa_1", name: "whatsapp-cs-1", revision: 1, status: "active" },
    };
    profiles = [{ id: "prof_wa_1", name: "whatsapp-cs-1", status: "active", catalogue: "whatsapp-cs" }];
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderAi();
    const copilotBtn = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Copilot",
    ) as HTMLButtonElement;
    await React.act(async () => {
      copilotBtn.click();
      await flushUi();
    });
    const alertBanner = container.querySelector('[role="alert"]');
    assert(
      alertBanner !== null &&
        alertBanner.textContent?.includes("Add and bind a WhatsApp AI specialist (@whatsapp-cs)") &&
        alertBanner.querySelector('a[href="/agents?recruit=1&role=whatsapp-cs"]') !== null,
      "handles waba_agent_profile_required refusal with clear message and hire CTA",
    );

    // 5. Verify zh-TW/zh-HK translations for Flow C labels
    for (const label of [
      "Add and bind a WhatsApp AI specialist (@whatsapp-cs) before enabling WhatsApp AI auto-reply.",
      "Add a WhatsApp AI specialist (@whatsapp-cs)",
      "No WABA agent profile",
      "WhatsApp AI auto-reply requires a dedicated WhatsApp CS Agent profile rather than your Personal Assistant.",
      "Ask a workspace owner to add @whatsapp-cs in Agents.",
      "WhatsApp AI specialist bound.",
      "Could not bind WhatsApp AI specialist.",
      "WhatsApp AI specialist",
      "Bound",
      "Manage agent",
      "No specialist bound to WhatsApp",
      "@{name} is ready in your workspace. Bind it as the default WhatsApp AI agent so auto-replies use your CS specialist instead of Personal Assistant.",
      "Bind @{name}",
    ]) {
      assert(translateUiText(label, "zh-TW") !== label, `missing zh-TW translation for ${label}`);
    }
  } finally {
    React.act(() => {
      root.unmount();
    });
    container.remove();
  }
}

async function main() {
  try {
    await testReleasePanelGenericPostInstallPair();
    await testWhatsAppAiControlAgentStatusAndRefusal();
    console.log("wabaPairedInstallAndAiControl checks passed");
  } finally {
    resetPrivateSession();
    for (const [name, desc] of prevDescriptors.entries()) {
      if (desc) Object.defineProperty(globalThis, name, desc);
      else delete (globalThis as Record<string, unknown>)[name];
    }
    if (prevCrypto) Object.defineProperty(globalThis, "crypto", prevCrypto);
    else delete (globalThis as Record<string, unknown>).crypto;
    if (prevActEnv) Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", prevActEnv);
    else delete (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT;
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
