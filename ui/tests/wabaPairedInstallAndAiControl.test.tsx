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

async function testReleasePanelWabaPairedProvision(): Promise<void> {
  const digest = `sha256:${"cd".repeat(32)}`;
  const app: PublicApp = {
    id: "waba",
    app: "waba",
    title: "WhatsApp Business",
    summary: "WhatsApp inbox and AI responder",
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
    app_id: "waba",
    app: "waba",
    recommended_version: "0.9.0",
    releases: [release],
  };

  const navAdapter: NavigationAdapter = {
    navigate: () => undefined,
    href: (href) => href,
    modifiedClicks: "browser",
  };

  const tracker = {
    existingProfiles: [] as Array<{ id: string; name: string; status: "active" | "archived"; catalogue: string | null }>,
    uploadBody: null as Record<string, unknown> | null,
    createBody: null as Record<string, unknown> | null,
    bindBody: null as Record<string, unknown> | null,
    createCalls: 0,
    failCreate: false,
  };

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();

    if (url.endsWith("/api/app-installations/upload/check") && method === "POST") {
      return jsonResponse({
        schema: 1,
        name: "waba",
        version: "0.9.0",
        digest,
        files: ["app.md"],
        committed: false,
        notes: ["No secrets detected."],
        secret_warnings: [],
        catalogue: { id: "waba", version: "0.9.0", digest },
        access_diff: { connections: { added: [], removed: [] }, capabilities: {} },
        compatibility: { schema: 1, declared: true, ok: true, compatible: true, checks: [] },
      });
    }
    if (url.endsWith("/api/app-installations/upload") && method === "POST") {
      tracker.uploadBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      return jsonResponse(
        {
          committed: true,
          install_id: "install_waba",
          name: "waba",
          title: "WhatsApp Business",
          version: "0.9.0",
          summary: "WhatsApp inbox and AI responder",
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
          catalogue: { id: "waba", version: "0.9.0", digest },
        },
        201,
      );
    }
    if (url.endsWith("/api/app-installations/install_waba") && method === "GET") {
      return jsonResponse({
        install_id: "install_waba",
        name: "waba",
        title: "WhatsApp Business",
        version: "0.9.0",
        summary: "WhatsApp inbox and AI responder",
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
        catalogue: { id: "waba", version: "0.9.0", digest },
      });
    }
    if (url.endsWith("/api/agent-roles") && method === "GET") {
      return jsonResponse({
        categories: [{ id: "support", label: "Support" }],
        roles: [
          {
            id: "whatsapp-cs",
            category: "support",
            title: "WhatsApp CS Agent",
            look: "whatsapp-cs",
            team_role: "worker",
            kind: "apps",
            job: "Replies on WhatsApp.",
            does: ["Replies to FAQs"],
            skills: [],
            tools: [],
            first_tasks: [],
            instructions: "You are WhatsApp CS Agent.",
          },
        ],
        install: { hosted: true, provider: "pi", endpoint_kind: "durable_object" },
      });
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
      if (tracker.failCreate) {
        return jsonResponse({ code: "temporary_error", error: "Profile store unavailable" }, 503);
      }
      return jsonResponse(
        {
          profile: {
            id: "prof_wa_1",
            alias: "whatsapp-cs-1",
            catalogue: "whatsapp-cs",
            model: "inherit",
            role: "WhatsApp CS Agent",
            runtimes: [],
            team_role: "worker",
          },
        },
        201,
      );
    }
    if (url.endsWith("/api/app-installations/install_waba/agent") && method === "GET") {
      return jsonResponse({
        install_id: "install_waba",
        digest,
        revision: 0,
        stale: false,
        agent: null,
      });
    }
    if (url.endsWith("/api/app-installations/install_waba/agent") && method === "POST") {
      tracker.bindBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      return jsonResponse({
        install_id: "install_waba",
        digest,
        revision: 1,
        stale: false,
        agent: {
          profile_id: "prof_wa_1",
          profile_revision: 1,
          profile: { id: "prof_wa_1", name: "whatsapp-cs-1", revision: 1, status: "active" },
        },
      });
    }
    return jsonResponse({}, 404);
  }) as typeof fetch;

  const container = document.createElement("div");
  document.body.appendChild(container);
  let root = createRoot(container);

  const renderPanel = async () => {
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
    // 1. Fresh install with no active whatsapp-cs profile -> default-checked checkbox,
    //    sequential upload + createAgentProfile + setAppAgent.
    allowPrivateReads();
    await renderPanel();
    await React.act(async () => {
      buttonWith("Review & install")!.click();
      await flushUi();
    });

    const opt = container.querySelector('[data-paired-specialist="whatsapp-cs"]');
    assert(opt !== null, "renders paired whatsapp-cs option on fresh waba install");
    const checkbox = opt.querySelector('input[type="checkbox"]') as HTMLInputElement;
    assert(checkbox.checked === true, "paired whatsapp-cs option is default-checked");
    assert(
      opt.textContent?.includes("WhatsApp AI 客服專員") &&
        opt.textContent?.includes("Human-only + Lightning auto-suggest mode"),
      "shows paired specialist label and human-only hint",
    );

    await React.act(async () => {
      buttonWith("Install 0.9.0")!.click();
      await flushUi();
    });

    assert(
      tracker.uploadBody !== null && !("provision_agent" in tracker.uploadBody),
      "upload sends exact locator shape without provision_agent",
    );
    assert(
      tracker.createCalls === 1 &&
        tracker.createBody?.alias === "whatsapp-cs-1" &&
        tracker.createBody?.catalogue === "whatsapp-cs",
      "creates whatsapp-cs-1 profile sequentially after upload",
    );
    assert(
      tracker.bindBody?.profile_id === "prof_wa_1",
      "binds created profile as default WABA agent via setAppAgent",
    );
    assert(
      container.textContent?.includes("Added @whatsapp-cs-1 as default inbox AI"),
      "Ready dialog confirms paired specialist added and bound",
    );

    // 2. Unchecking keeps WABA install only without creating profile.
    resetPrivateSession();
    allowPrivateReads();
    tracker.uploadBody = null;
    tracker.createBody = null;
    tracker.bindBody = null;
    tracker.createCalls = 0;
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderPanel();
    await React.act(async () => {
      buttonWith("Review & install")!.click();
      await flushUi();
    });
    const checkbox2 = container.querySelector(
      '[data-paired-specialist="whatsapp-cs"] input[type="checkbox"]',
    ) as HTMLInputElement;
    await React.act(async () => {
      checkbox2.click();
      await flushUi(3);
    });
    await React.act(async () => {
      buttonWith("Install 0.9.0")!.click();
      await flushUi();
    });
    assert(
      tracker.uploadBody !== null && tracker.createCalls === 0 && tracker.bindBody === null,
      "unchecked option skips profile creation and bind",
    );

    // 3. Failure in step 2 after install succeeds emits non-fatal notice with Add @whatsapp-cs link.
    resetPrivateSession();
    allowPrivateReads();
    tracker.failCreate = true;
    tracker.createCalls = 0;
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderPanel();
    await React.act(async () => {
      buttonWith("Review & install")!.click();
      await flushUi();
    });
    await React.act(async () => {
      buttonWith("Install 0.9.0")!.click();
      await flushUi();
    });
    assert(
      container.textContent?.includes("WhatsApp Business 0.9.0 installed") &&
        container.textContent?.includes("could not add @whatsapp-cs automatically") &&
        container.querySelector('a[href="/agents?recruit=1&role=whatsapp-cs"]') !== null,
      "step 2 failure keeps install successful and renders non-fatal notice with hire link",
    );

    // 4. Existing active whatsapp-cs profile hides the paired option.
    resetPrivateSession();
    allowPrivateReads();
    tracker.failCreate = false;
    tracker.existingProfiles = [
      { id: "prof_wa_existing", name: "whatsapp-cs-1", status: "active", catalogue: "whatsapp-cs" },
    ];
    React.act(() => {
      root.unmount();
    });
    root = createRoot(container);
    await renderPanel();
    await React.act(async () => {
      buttonWith("Review & install")!.click();
      await flushUi();
    });
    assert(
      container.querySelector('[data-paired-specialist="whatsapp-cs"]') === null,
      "hides paired specialist option when an active whatsapp-cs profile already exists",
    );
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

    // 5. Verify zh-TW/zh-HK translations for all new ReleasePanel + WhatsAppAiControlSection strings
    for (const label of [
      "Also add `WhatsApp AI 客服專員` (`@whatsapp-cs`) as default inbox AI",
      "Unchecking keeps WABA in Human-only + Lightning auto-suggest mode.",
      "Adding @whatsapp-cs…",
      "Added @{alias} as default inbox AI. Connections and execution keep their own approval checks.",
      "Installed {version} and added @{alias}, but could not bind it as default inbox AI: {reason}. You can bind it in Manage.",
      "Installed {version}, but could not add @whatsapp-cs automatically: {reason}. You can add it from Agents.",
      "Installed package {version} and added @{alias} as default inbox AI.",
      "Add @whatsapp-cs",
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
    await testReleasePanelWabaPairedProvision();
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
