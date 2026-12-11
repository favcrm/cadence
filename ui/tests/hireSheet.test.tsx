import { Window } from "happy-dom";

const win = new Window({ url: "http://127.0.0.1/" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
  HTMLInputElement: win.HTMLInputElement,
  HTMLSelectElement: win.HTMLSelectElement,
  HTMLTextAreaElement: win.HTMLTextAreaElement,
  HTMLDialogElement: (win as unknown as { HTMLDialogElement?: unknown }).HTMLDialogElement ?? win.HTMLElement,
  SVGElement: win.SVGElement,
  Node: win.Node,
  Event: win.Event,
  MouseEvent: win.MouseEvent,
  KeyboardEvent: win.KeyboardEvent,
  CustomEvent: win.CustomEvent,
  MutationObserver: win.MutationObserver,
  addEventListener: win.addEventListener.bind(win),
  removeEventListener: win.removeEventListener.bind(win),
  IS_REACT_ACT_ENVIRONMENT: true,
});

import React from "react";
import { createRoot } from "react-dom/client";
import HireSheet from "../src/features/agents/HireSheet";
import { translateUiText } from "../src/lib/locale";
import { allowPrivateReads, resetPrivateSession } from "../src/lib/privateSession";
import { NavigationProvider, type NavigationAdapter } from "../screen-ui/src/navigation";
import { resources } from "../src/lib/resources";
import type { AgentRole, AgentRolesPayload, HiredProfile } from "../src/lib/types";

declare const process: { exit(code?: number): never };

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`hireSheet: ${msg}`);
}

function assertEq<T>(actual: T, expected: T, msg: string): void {
  if (actual !== expected) {
    throw new Error(`hireSheet: ${msg} (expected ${String(expected)}, got ${String(actual)})`);
  }
}

function deferred<T = void>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

async function main() {
  const appsFetched = deferred();
  const settingsFetched = deferred();
  const appsReady = deferred();

  const unsubscribe = resources.apps.subscribe(() => {
    if (resources.apps.get().data !== undefined) {
      appsReady.resolve();
    }
  });
  if (resources.apps.get().data !== undefined) {
    appsReady.resolve();
  }

  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.includes("/api/apps")) {
      appsFetched.resolve();
      return new Response(
        JSON.stringify({
          apps: [
            { name: "social-content", title: "Social Content", project: "main", screens: ["main"], state: "active", approved: true },
            { name: "ads-studio", title: "Ads Studio", project: "", state: "removed", approved: true },
            { name: "calendar", title: "Calendar", project: "", state: "disabled", approved: true },
            { name: "pending-app", title: "Pending App", project: "", state: "active", approved: false },
            { name: "removed-bool-app", title: "Removed Bool App", project: "", removed: true, approved: true },
          ],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    if (url.includes("/api/settings/agents")) {
      settingsFetched.resolve();
      return new Response(
        JSON.stringify({ config: { models: [] } }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  const role: AgentRole = {
    id: "digital-marketer",
    category: "marketing",
    title: "Digital Marketer",
    look: "content",
    team_role: "worker",
    kind: "apps",
    job: "Drafts social posts and audits ads spend.",
    does: ["Drafts campaign posts"],
    skills: ["company-outputs"],
    tools: ["Social Content app (read, draft)", "Ads Studio app (read, stage proposals)"],
    first_tasks: ["Audit weekly spend"],
    instructions: "You are a Digital Marketer.",
    recommended_apps: [
      { app_key: "social-content", access: "draft", default_bind: true },
      { app_key: "ads-studio", access: "draft", default_bind: true },
      { app_key: "calendar", access: "read", default_bind: false },
      { app_key: "pending-app", access: "read", default_bind: false },
      { app_key: "removed-bool-app", access: "read", default_bind: false },
    ],
    disabled_tools: ["mail", "ops"],
    context_seed: "# Marketing Playbook",
  };
  const payload: AgentRolesPayload = {
    categories: [{ id: "marketing", label: "Marketing" }],
    roles: [role],
    install: { hosted: true, provider: "pi", endpoint_kind: "durable_object" },
  };

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const navAdapter: NavigationAdapter = {
    navigate: () => undefined,
    href: (href) => href,
    modifiedClicks: "browser",
  };
  let closedCount = 0;
  await React.act(async () => {
    root.render(
      <NavigationProvider adapter={navAdapter}>
        <HireSheet
          role={role}
          payload={payload}
          alias="marketer-1"
          taken={[]}
          onClose={() => {
            closedCount += 1;
          }}
          onHired={() => undefined}
        />
      </NavigationProvider>,
    );
  });
  await Promise.all([appsFetched.promise, settingsFetched.promise, appsReady.promise]);
  await React.act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
  unsubscribe();

  const text = document.body.textContent ?? "";
  const dialog = document.querySelector('[role="dialog"][data-modal="hire"]');
  assert(dialog !== null, "renders centered hire modal dialog");
  assert(dialog.getAttribute("aria-modal") === "true", "marks hire modal aria-modal=true");
  assert(text.includes("Marketing"), "shows Marketing category label");
  assert(text.includes("Recommended apps"), "shows Recommended apps heading");
  assert(text.includes("social-content · Read & draft · Installed"), "shows installed app status");
  assert(text.includes("ads-studio · Read & draft · Review & install"), "shows owner review & install link for missing app");
  assert(text.includes("calendar · Read-only · Review & install"), "shows read-only access label on missing app link");
  const adsLink = document.querySelector('a[data-install-recommended-app="ads-studio"]');
  assert(adsLink?.getAttribute("href") === "/apps/catalog/ads-studio", "links missing ads-studio chip to catalog review page");
  const calLink = document.querySelector('a[data-install-recommended-app="calendar"]');
  assert(calLink?.getAttribute("href") === "/apps/catalog/calendar", "links missing calendar chip to catalog review page");
  assert(
    document.querySelector('a[data-install-recommended-app="pending-app"]')?.getAttribute("href") ===
      "/apps/catalog/pending-app",
    "unapproved app row is treated as missing in HireSheet",
  );
  assert(
    document.querySelector('a[data-install-recommended-app="removed-bool-app"]')?.getAttribute("href") ===
      "/apps/catalog/removed-bool-app",
    "truthy removed app row is treated as missing in HireSheet",
  );
  assert(document.querySelector('a[data-install-recommended-app="social-content"]') === null, "installed app stays non-link chip");
  assert(text.includes("Starter playbook seeded at hire"), "shows starter playbook chip");
  assert(text.includes("Disabled tool groups: mail, ops"), "shows disabled tool groups note");
  assert(!text.includes("planned"), "does not display stale planned chip");

  // Verify zh-TW translations for all CAD-2857 / CAD-2936 HireSheet & AppInstallCard labels.
  for (const label of [
    "Marketing",
    "Recommended apps",
    "Read & draft",
    "Read-only",
    "Installed",
    "Install later",
    "Hosted App",
    "Not installed",
    "Review & install",
    "Browse Apps",
    "View in Apps",
    "Open app",
    "Starter playbook seeded at hire",
    "Owner approval required before external sends",
    "Customize job, model & capabilities",
  ]) {
    assert(translateUiText(label, "zh-TW") !== label, `missing zh-TW translation for ${label}`);
  }

  await React.act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  assert(dialog.hasAttribute("data-closing"), "Escape marks DrawerShell modal closing");
  await React.act(async () => {
    dialog.dispatchEvent(new Event("transitionend", { bubbles: true }));
  });
  assert(closedCount === 1, "Escape key completes onClose");

  root.unmount();

  await testPairedWabaInstallAndHire(navAdapter);
  console.log("hireSheet checks passed");
}

async function flushUi(ticks = 8): Promise<void> {
  for (let i = 0; i < ticks; i += 1) {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

async function testPairedWabaInstallAndHire(navAdapter: NavigationAdapter): Promise<void> {
  allowPrivateReads();
  const digest = `sha256:${"ab".repeat(32)}`;
  const wabaRole: AgentRole = {
    id: "whatsapp-cs",
    category: "support",
    title: "WhatsApp CS Agent",
    look: "whatsapp-cs",
    team_role: "worker",
    kind: "apps",
    job: "Replies to inbound WhatsApp customer messages.",
    does: ["Answers customer FAQs on WhatsApp"],
    skills: [],
    tools: ["WhatsApp (read, draft)"],
    first_tasks: ["Connect WhatsApp"],
    instructions: "You are WhatsApp CS Agent.",
    recommended_apps: [{ app_key: "waba", access: "draft", default_bind: true }],
  };
  const payload: AgentRolesPayload = {
    categories: [{ id: "support", label: "Support" }],
    roles: [wabaRole],
    install: { hosted: true, provider: "pi", endpoint_kind: "durable_object" },
  };

  const tracker = {
    installedWaba: false,
    uploadCalls: 0,
    createProfileCalls: 0,
    setAppAgentCalls: 0,
    failCreateProfile: false,
    failSetAppAgent: false,
    lastCreateBody: null as Record<string, unknown> | null,
    lastUploadBody: null as Record<string, unknown> | null,
    lastBindBody: null as Record<string, unknown> | null,
  };

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    const json = (body: unknown, status = 200) =>
      new Response(JSON.stringify(body), {
        status,
        headers: { "content-type": "application/json" },
      });

    if (url.includes("/api/apps")) {
      return json({
        apps: tracker.installedWaba
          ? [{ name: "waba", title: "WhatsApp", project: "", state: "active", approved: true }]
          : [],
      });
    }
    if (url.includes("/api/settings/agents")) {
      return json({ config: { models: [] } });
    }
    if (url.endsWith("/api/public-apps/waba")) {
      return json({
        ok: true,
        data: {
          app: {
            id: "waba",
            app: "waba",
            title: "WhatsApp Business",
            summary: "WhatsApp inbox and AI responder",
            version: "0.9.0",
            digest,
            installable: true,
            listing: { publisher: "Cadence" },
          },
        },
      });
    }
    if (url.endsWith("/api/public-apps/waba/versions")) {
      return json({
        app_id: "waba",
        app: "waba",
        recommended_version: "0.9.0",
        releases: [
          {
            version: "0.9.0",
            digest,
            installable: true,
            unavailableReason: null,
            release_notes: null,
          },
        ],
      });
    }
    if (url.endsWith("/api/app-installations/upload") && method === "POST") {
      tracker.uploadCalls += 1;
      tracker.lastUploadBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      tracker.installedWaba = true;
      return json(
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
          files: [],
          capabilities: {},
          connection_slots: [],
          catalogue: { id: "waba", version: "0.9.0", digest },
        },
        201,
      );
    }
    if (url.endsWith("/api/agent-profiles") && method === "POST") {
      tracker.createProfileCalls += 1;
      tracker.lastCreateBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      if (tracker.failCreateProfile) {
        return json({ code: "temporary_error", error: "Profile store busy" }, 503);
      }
      return json(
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
      return json({
        install_id: "install_waba",
        digest,
        revision: 0,
        stale: false,
        agent: null,
      });
    }
    if (url.endsWith("/api/app-installations/install_waba/agent") && method === "POST") {
      tracker.setAppAgentCalls += 1;
      tracker.lastBindBody = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      if (tracker.failSetAppAgent) {
        return json({ code: "capability_unavailable", error: "Binding failed" }, 503);
      }
      return json({
        install_id: "install_waba",
        digest,
        revision: 1,
        stale: false,
        agent: {
          profile_id: "prof_wa_1",
          profile_revision: 1,
          profile: {
            id: "prof_wa_1",
            name: "whatsapp-cs-1",
            revision: 1,
            status: "active",
          },
        },
      });
    }
    return json({}, 404);
  }) as typeof fetch;

  await React.act(async () => {
    await resources.apps.refresh();
    await flushUi();
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  let root = createRoot(container);
  const hiredProfiles: HiredProfile[] = [];

  try {
    // 1. Catalog metadata loads -> checkbox default-checked, dynamic button label,
    //    and partial failure at step 2 recovers on retry without double-installing.
    tracker.failCreateProfile = true;
    await React.act(async () => {
      root.render(
        <NavigationProvider adapter={navAdapter}>
          <HireSheet
            role={wabaRole}
            payload={payload}
            alias="whatsapp-cs-1"
            taken={[]}
            onClose={() => undefined}
            onHired={(profile) => hiredProfiles.push(profile)}
          />
        </NavigationProvider>,
      );
      await flushUi();
    });

    const modal = () => document.querySelector('[role="dialog"][data-modal="hire"]') as HTMLElement;
    const checkboxLabel = modal().querySelector('[data-paired-install-app="waba"]');
    assert(checkboxLabel !== null, "renders paired app install checkbox for missing waba");
    const checkbox = checkboxLabel.querySelector('input[type="checkbox"]') as HTMLInputElement;
    assert(checkbox.checked === true, "paired waba install checkbox is checked by default");
    assert(
      checkboxLabel.textContent?.includes("v0.9.0") &&
        checkboxLabel.textContent?.includes("Cadence"),
      "shows app version and verified catalog publisher",
    );

    const submitBtn = () =>
      modal().querySelector('button[type="submit"][form="hire-agent-form"]') as HTMLButtonElement;
    assert(
      submitBtn().textContent?.includes("Install waba & Add @whatsapp-cs-1"),
      `expected dynamic button label, got: ${submitBtn().textContent}`,
    );

    // Toggling off updates button label back to Add <name>; toggling back restores paired label.
    await React.act(async () => {
      checkbox.click();
      await flushUi(3);
    });
    assert(
      submitBtn().textContent?.trim() === "Add whatsapp-cs-1",
      "unchecking restores plain Add button label",
    );
    await React.act(async () => {
      checkbox.click();
      await flushUi(3);
    });
    assert(
      submitBtn().textContent?.includes("Install waba & Add @whatsapp-cs-1"),
      "re-checking restores paired button label",
    );

    // First submit: step 1 upload succeeds, step 2 createAgentProfile fails -> truthful recovery notice.
    await React.act(async () => {
      submitBtn().click();
      await flushUi();
    });
    assertEq(tracker.uploadCalls, 1, "step 1 uploaded waba once");
    assertEq(tracker.createProfileCalls, 1, "step 2 attempted createAgentProfile");
    assert(
      tracker.lastUploadBody !== null &&
        !("provision_agent" in tracker.lastUploadBody) &&
        (tracker.lastUploadBody.catalogue as { id?: string; version?: string; digest?: string })?.id === "waba",
      "upload sends only pinned catalogue locator without provision_agent",
    );
    assert(
      modal().textContent?.includes("Installed waba, but adding @whatsapp-cs-1 failed"),
      "shows truthful partial-failure recovery message after step 1 succeeded",
    );
    assertEq(hiredProfiles.length, 0, "does not call onHired when step 2 failed");

    // Retry: skips step 1 upload (no double-install!), succeeds step 2 & step 3 bind!
    tracker.failCreateProfile = false;
    await React.act(async () => {
      submitBtn().click();
      await flushUi();
    });
    assertEq(tracker.uploadCalls, 1, "retry does not double-install waba");
    assertEq(tracker.createProfileCalls, 2, "retry finishes createAgentProfile");
    assert(
      tracker.lastCreateBody !== null &&
        !("install_apps" in tracker.lastCreateBody) &&
        !("bind_default_apps" in tracker.lastCreateBody),
      "createAgentProfile sends no install_apps or bind_default_apps fields",
    );
    assertEq(tracker.setAppAgentCalls, 1, "step 3 bound default agent on install_waba");
    assert(
      tracker.lastBindBody?.profile_id === "prof_wa_1",
      "setAppAgent binds newly created profile id",
    );
    assert(hiredProfiles.length === 1 && hiredProfiles[0].id === "prof_wa_1", "completes onHired");

    // 2. Step 3 bind failure after step 1+2 succeed shows truthful partial-completion panel.
    tracker.installedWaba = false;
    tracker.uploadCalls = 0;
    tracker.createProfileCalls = 0;
    tracker.setAppAgentCalls = 0;
    tracker.failSetAppAgent = true;
    hiredProfiles.length = 0;
    await React.act(async () => {
      await resources.apps.refresh();
      root.unmount();
    });
    root = createRoot(container);
    await React.act(async () => {
      root.render(
        <NavigationProvider adapter={navAdapter}>
          <HireSheet
            role={wabaRole}
            payload={payload}
            alias="whatsapp-cs-1"
            taken={[]}
            onClose={() => undefined}
            onHired={(profile) => hiredProfiles.push(profile)}
          />
        </NavigationProvider>,
      );
      await flushUi();
    });
    await React.act(async () => {
      submitBtn().click();
      await flushUi();
    });
    assertEq(tracker.uploadCalls, 1, "step 1 uploaded in partial bind test");
    assertEq(tracker.createProfileCalls, 1, "step 2 created profile in partial bind test");
    assertEq(tracker.setAppAgentCalls, 1, "step 3 attempted bind in partial bind test");
    assert(
      modal().querySelector('[data-hire-bind-partial="true"]') !== null &&
        modal().textContent?.includes("Open waba settings") &&
        modal().querySelector('a[href="/apps/manage/install_waba"]') !== null,
      "step 3 bind failure shows partial-completion notice with link to /apps/manage/install_waba",
    );
    assertEq(hiredProfiles.length, 0, "waits for Done click when bind step failed");
    const doneBtn = [...modal().querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Done",
    ) as HTMLButtonElement;
    await React.act(async () => {
      doneBtn.click();
      await flushUi(3);
    });
    assertEq(hiredProfiles.length, 1, "Done button completes onHired");

    // Verify zh-TW/zh-HK translations for new HireSheet paired-install strings.
    for (const label of [
      "Install with hire",
      "Also install {app} (v{version}) & bind as default AI",
      "Also install {app} (v{version})",
      "Verified catalog release · {publisher}",
      "Verified catalog release",
      "Catalog release details unavailable for {app}.",
      "Open in Apps catalog",
      "Could not install {app}: {error}",
      "Installed {apps}, but adding @{name} failed: {error}. Retry to finish adding @{name}.",
      "Installing {app}…",
      "Binding default AI…",
      "Install {app} & Add @{name}",
      "Install {count} apps & Add @{name}",
      "Finish app binding anytime in Apps.",
      "Added @{name}.",
      "Could not bind @{name} as default AI for {apps}: {reason}. Open app settings to bind it manually.",
      "Open {app} settings",
    ]) {
      assert(translateUiText(label, "zh-TW") !== label, `missing zh-TW translation for ${label}`);
    }
  } finally {
    await React.act(async () => {
      root.unmount();
    });
    container.remove();
    resetPrivateSession();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
