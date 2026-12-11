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
import RecommendedAppsReminder from "../src/features/agents/RecommendedAppsReminder";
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
      return jsonResponse({
        apps: [
          { name: "social-content", title: "Social Content", project: "main", screens: ["main"], state: "active", approved: true },
          { name: "ads-studio", title: "Ads Studio", project: "", state: "removed", approved: true },
          { name: "calendar", title: "Calendar", project: "", state: "disabled", approved: true },
          { name: "pending-app", title: "Pending App", project: "", state: "active", approved: false },
          { name: "removed-bool-app", title: "Removed Bool App", project: "", removed: true, approved: true },
        ],
      });
    }
    if (url.includes("/api/settings/agents")) {
      settingsFetched.resolve();
      return jsonResponse({ config: { models: [] } });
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
    await flushUi(3);
  });
  unsubscribe();

  const text = document.body.textContent ?? "";
  const dialog = document.querySelector('[role="dialog"][data-modal="hire"]');
  assert(dialog !== null, "renders centered hire modal dialog");
  assert(dialog.getAttribute("aria-modal") === "true", "marks hire modal aria-modal=true");
  assert(text.includes("Marketing"), "shows Marketing category label");
  assert(text.includes("Recommended apps"), "shows Recommended apps heading");
  assert(
    text.includes("social-content · Primary app · Read & draft · Installed"),
    "shows installed primary app status pill",
  );
  assert(
    text.includes("ads-studio · Primary app · Read & draft · Not installed"),
    "shows missing primary app status pill",
  );
  assert(
    text.includes("calendar · Optional · Read-only · Not installed"),
    "shows optional missing app status pill",
  );
  assert(
    dialog.querySelector('input[type="checkbox"]') === null,
    "Step 1 has no inline app install checkboxes",
  );
  assert(
    dialog.querySelector('a[data-install-recommended-app]') === null,
    "Step 1 pills are clean read-only status badges",
  );
  for (const key of ["pending-app", "removed-bool-app"]) {
    const pill = dialog.querySelector(`[data-recommended-app="${key}"]`);
    assert(
      pill?.textContent?.includes("Not installed") ?? false,
      `${key} is treated as Not installed in Step 1`,
    );
  }
  assert(text.includes("Starter playbook seeded at hire"), "shows starter playbook chip");
  assert(text.includes("Disabled tool groups: mail, ops"), "shows disabled tool groups note");
  assert(!text.includes("planned"), "does not display stale planned chip");

  for (const label of [
    "Marketing",
    "Recommended apps",
    "Primary app",
    "Optional",
    "Read & draft",
    "Read-only",
    "Installed",
    "Not installed",
    "Installed & Bound",
    "Installed · Unbound",
    "Missing apps can be installed right after adding this specialist.",
    "Add @{name}",
    "Connect Workspace Apps",
    "Added @{name} to your workspace.",
    "Primary apps · Auto-bind as default AI",
    "Optional companion apps",
    "Install & Bind",
    "Install all primary ({count})",
    "Set as default AI",
    "Binding…",
    "Pre-filled for the role. Edit or keep as is.",
    "Connected ✓",
    "Installed ✓",
    "Do this later",
    "Missing required app: {apps}",
    "Missing required apps: {apps}",
    "Primary app not bound yet: {apps}",
    "Install now",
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

  await testTwoAppWhatsappCsFlow(navAdapter);
  await testMultiAppDigitalMarketerStep2AndIsolation(navAdapter);
  await testPersistentReminderBanner(navAdapter);
  console.log("hireSheet checks passed");
}

/** 2-app role (`whatsapp-cs`: `waba` primary + `crm` optional):
 *  Case A: `waba` missing -> Step 1 creates profile cleanly -> Step 2 Install & Bind `waba` + Install `crm`.
 *  Case B: `waba` already installed & unbound -> Step 1 shows Installed · Unbound -> Step 2 offers 1-click Set as default AI. */
async function testTwoAppWhatsappCsFlow(navAdapter: NavigationAdapter): Promise<void> {
  resetPrivateSession();
  allowPrivateReads();
  const digest = `sha256:${"ab".repeat(32)}`;
  const role: AgentRole = {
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
    recommended_apps: [
      { app_key: "waba", access: "draft", default_bind: true },
      { app_key: "crm", access: "read", default_bind: false },
    ],
  };
  const payload: AgentRolesPayload = {
    categories: [{ id: "support", label: "Support" }],
    roles: [role],
    install: { hosted: true, provider: "pi", endpoint_kind: "durable_object" },
  };

  const tracker = {
    installedKeys: new Set<string>(),
    boundAgents: new Map<string, { id: string; name: string } | null>(),
    uploads: [] as string[],
    createBodies: [] as Array<Record<string, unknown>>,
    setAgents: [] as Array<{ installId: string; profileId: string }>,
  };

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();

    if (url.endsWith("/api/apps")) {
      return jsonResponse({
        apps: [...tracker.installedKeys].map((name) => ({
          name,
          title: name.toUpperCase(),
          project: "main",
          state: "active",
          approved: true,
        })),
      });
    }
    if (url.includes("/api/app-installations?include_shared=1")) {
      return jsonResponse({
        installations: [...tracker.installedKeys].map((name) => ({
          install_id: `install_${name}`,
          name,
          version: "1.0.0",
          digest,
          installed_by: "owner",
          approved: true,
          state: "active",
        })),
      });
    }
    if (url.endsWith("/api/settings/agents")) {
      return jsonResponse({ config: { models: [] } });
    }
    for (const appKey of ["waba", "crm"]) {
      if (url.endsWith(`/api/public-apps/${appKey}`) && method === "GET") {
        return jsonResponse({
          ok: true,
          data: {
            app: {
              id: appKey,
              app: appKey,
              title: appKey === "waba" ? "WhatsApp Business" : "CRM",
              summary: `${appKey} app`,
              version: "1.0.0",
              digest,
              installable: true,
              listing: { publisher: "Cadence" },
            },
          },
        });
      }
      if (url.endsWith(`/api/public-apps/${appKey}/versions`) && method === "GET") {
        return jsonResponse({
          app_id: appKey,
          app: appKey,
          recommended_version: "1.0.0",
          releases: [
            {
              version: "1.0.0",
              digest,
              installable: true,
              unavailableReason: null,
              release_notes: null,
            },
          ],
        });
      }
    }
    if (url.endsWith("/api/agent-profiles") && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      tracker.createBodies.push(body);
      return jsonResponse(
        {
          profile: {
            id: "prof_wa_1",
            alias: String(body.alias ?? "whatsapp-cs-1"),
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
    if (url.endsWith("/api/app-installations/upload") && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}")) as { catalogue?: { id?: string } };
      const id = body.catalogue?.id ?? "unknown";
      tracker.uploads.push(id);
      tracker.installedKeys.add(id);
      if (!tracker.boundAgents.has(id)) tracker.boundAgents.set(id, null);
      return jsonResponse({ install_id: `install_${id}`, app: id, version: "1.0.0", digest });
    }
    const agentMatch = url.match(/\/api\/app-installations\/install_([^/]+)\/agent$/);
    if (agentMatch && method === "GET") {
      const appKey = agentMatch[1];
      const current = tracker.boundAgents.get(appKey) ?? null;
      return jsonResponse({
        install_id: `install_${appKey}`,
        digest,
        revision: 1,
        stale: false,
        agent: current
          ? { profile_id: current.id, profile_revision: 1, profile: { ...current, revision: 1, status: "active" } }
          : null,
      });
    }
    if (agentMatch && method === "POST") {
      const appKey = agentMatch[1];
      const body = JSON.parse(String(init?.body ?? "{}")) as { profile_id?: string };
      tracker.setAgents.push({ installId: `install_${appKey}`, profileId: body.profile_id ?? "" });
      const agent = { id: body.profile_id ?? "", name: "whatsapp-cs-1" };
      tracker.boundAgents.set(appKey, agent);
      return jsonResponse({
        install_id: `install_${appKey}`,
        digest,
        revision: 2,
        stale: false,
        agent: { profile_id: agent.id, profile_revision: 1, profile: { ...agent, revision: 1, status: "active" } },
      });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  await React.act(async () => {
    await resources.apps.refresh();
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  let root = createRoot(container);
  let hiredCount = 0;

  await React.act(async () => {
    root.render(
      <NavigationProvider adapter={navAdapter}>
        <HireSheet
          role={role}
          payload={payload}
          alias="whatsapp-cs-1"
          taken={[]}
          onClose={() => undefined}
          onHired={() => {
            hiredCount += 1;
          }}
        />
      </NavigationProvider>,
    );
    await flushUi();
  });

  const modal = () => document.querySelector('[role="dialog"][data-modal="hire"]')!;
  assert(modal().querySelector('input[type="checkbox"]') === null, "no checkbox in Step 1");

  const form = modal().querySelector("#hire-agent-form") as HTMLFormElement;
  await React.act(async () => {
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await flushUi();
  });

  // Step 1 submits clean createAgentProfile only & transitions into Step 2.
  assertEq(tracker.createBodies.length, 1, "creates profile once");
  assert(!("install_apps" in tracker.createBodies[0]), "no install_apps wire field");
  assert(!("bind_default_apps" in tracker.createBodies[0]), "no bind_default_apps wire field");
  assertEq(tracker.uploads.length, 0, "does not auto-upload during Step 1 submit");
  assert(modal().querySelector('[data-hire-step="connect"]') !== null, "transitions to Step 2");

  // Single missing primary does NOT show bulk button.
  assert(modal().querySelector('[data-install-all-primary]') === null, "no bulk button for 1 primary app");

  // Install & Bind WABA (Primary)
  const wabaBtn = modal().querySelector('[data-companion-action="install-bind"][data-app-key="waba"]') as HTMLButtonElement;
  assert(wabaBtn !== null, "renders Install & Bind button for waba");
  await React.act(async () => {
    wabaBtn.click();
    await flushUi();
  });
  assertEq(tracker.uploads.join(","), "waba", "installs waba in Step 2");
  assertEq(tracker.setAgents.length, 1, "binds whatsapp-cs-1 to waba");
  assertEq(tracker.setAgents[0].installId, "install_waba", "targets install_waba");
  assert(modal().querySelector('[data-companion-done-app="waba"]') !== null, "marks waba Connected");

  // Install CRM (Optional) — must NOT bind default agent.
  const crmBtn = modal().querySelector('[data-companion-action="install"][data-app-key="crm"]') as HTMLButtonElement;
  assert(crmBtn !== null, "renders Install button for optional crm");
  await React.act(async () => {
    crmBtn.click();
    await flushUi();
  });
  assertEq(tracker.uploads.join(","), "waba,crm", "installs crm");
  assertEq(tracker.setAgents.length, 1, "does NOT bind default agent on optional crm");
  assert(modal().querySelector('[data-companion-done-app="crm"]') !== null, "marks crm Installed");

  const doneBtn = modal().querySelector('[data-companion-finish="true"]') as HTMLButtonElement;
  await React.act(async () => {
    doneBtn.click();
    await flushUi(3);
  });
  assertEq(hiredCount, 1, "Done calls onHired");

  React.act(() => {
    root.unmount();
  });

  // Case B: `waba` already installed & unbound, `crm` already installed -> Step 1 shows Installed · Unbound,
  // Step 2 offers 1-click "Set as default AI" without re-installing.
  tracker.installedKeys = new Set(["waba", "crm"]);
  tracker.boundAgents.set("waba", null);
  tracker.uploads = [];
  tracker.setAgents = [];
  await React.act(async () => {
    await resources.apps.refresh();
  });

  root = createRoot(container);
  await React.act(async () => {
    root.render(
      <NavigationProvider adapter={navAdapter}>
        <HireSheet
          role={role}
          payload={payload}
          alias="whatsapp-cs-2"
          taken={["whatsapp-cs-1"]}
          onClose={() => undefined}
          onHired={() => undefined}
        />
      </NavigationProvider>,
    );
    await flushUi();
  });

  const wabaPill = modal().querySelector('[data-recommended-app="waba"]');
  assert(wabaPill?.textContent?.includes("Installed · Unbound") ?? false, "Step 1 marks installed unbound primary app");

  const form2 = modal().querySelector("#hire-agent-form") as HTMLFormElement;
  await React.act(async () => {
    form2.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await flushUi();
  });
  assert(modal().querySelector('[data-hire-step="connect"]') !== null, "opens Step 2 for unbound primary app");

  const bindBtn = modal().querySelector('[data-companion-action="bind"][data-app-key="waba"]') as HTMLButtonElement;
  assert(bindBtn !== null, "offers 1-click Set as default AI");
  await React.act(async () => {
    bindBtn.click();
    await flushUi();
  });
  assertEq(tracker.uploads.length, 0, "does not re-upload already installed waba");
  assertEq(tracker.setAgents.length, 1, "binds already installed waba");

  React.act(() => {
    root.unmount();
  });
  container.remove();
}

/** 3-app role (`digital-marketer`: `waba` + `accounting` primary + `social-content` optional):
 *  verifies "Install all primary (2)" bulk action + per-row error isolation when one primary app fails. */
async function testMultiAppDigitalMarketerStep2AndIsolation(navAdapter: NavigationAdapter): Promise<void> {
  resetPrivateSession();
  allowPrivateReads();
  const digest = `sha256:${"cd".repeat(32)}`;
  const role: AgentRole = {
    id: "digital-marketer",
    category: "marketing",
    title: "Digital Marketer",
    look: "content",
    team_role: "worker",
    kind: "apps",
    job: "Runs WhatsApp campaigns and reconciles ad spend.",
    does: ["Coordinates campaigns"],
    skills: [],
    tools: ["waba", "accounting", "social-content"],
    first_tasks: ["Audit channels"],
    instructions: "You are Digital Marketer.",
    recommended_apps: [
      { app_key: "waba", access: "draft", default_bind: true },
      { app_key: "accounting", access: "draft", default_bind: true },
      { app_key: "social-content", access: "draft", default_bind: false },
    ],
  };
  const payload: AgentRolesPayload = {
    categories: [{ id: "marketing", label: "Marketing" }],
    roles: [role],
    install: { hosted: true, provider: "pi", endpoint_kind: "durable_object" },
  };

  const tracker = {
    failUploadFor: new Set<string>(["accounting"]),
    installedKeys: new Set<string>(),
    boundAgents: new Set<string>(),
    uploads: [] as string[],
    binds: [] as string[],
  };

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();

    if (url.endsWith("/api/apps")) {
      return jsonResponse({
        apps: [...tracker.installedKeys].map((name) => ({
          name,
          title: name,
          project: "main",
          state: "active",
          approved: true,
        })),
      });
    }
    if (url.includes("/api/app-installations?include_shared=1")) {
      return jsonResponse({
        installations: [...tracker.installedKeys].map((name) => ({
          install_id: `install_${name}`,
          name,
          version: "1.0.0",
          digest,
          installed_by: "owner",
          approved: true,
          state: "active",
        })),
      });
    }
    if (url.endsWith("/api/settings/agents")) {
      return jsonResponse({ config: { models: [] } });
    }
    for (const appKey of ["waba", "accounting", "social-content"]) {
      if (url.endsWith(`/api/public-apps/${appKey}`) && method === "GET") {
        return jsonResponse({
          ok: true,
          data: {
            app: {
              id: appKey,
              app: appKey,
              title: appKey,
              summary: `${appKey} app`,
              version: "1.0.0",
              digest,
              installable: true,
              listing: { publisher: "Cadence" },
            },
          },
        });
      }
      if (url.endsWith(`/api/public-apps/${appKey}/versions`) && method === "GET") {
        return jsonResponse({
          app_id: appKey,
          app: appKey,
          recommended_version: "1.0.0",
          releases: [
            {
              version: "1.0.0",
              digest,
              installable: true,
              unavailableReason: null,
              release_notes: null,
            },
          ],
        });
      }
    }
    if (url.endsWith("/api/agent-profiles") && method === "POST") {
      return jsonResponse(
        {
          profile: {
            id: "prof_dm_1",
            alias: "marketer-1",
            catalogue: "digital-marketer",
            model: "inherit",
            role: "Digital Marketer",
            runtimes: [],
            team_role: "worker",
          },
        },
        201,
      );
    }
    if (url.endsWith("/api/app-installations/upload") && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}")) as { catalogue?: { id?: string } };
      const id = body.catalogue?.id ?? "unknown";
      if (tracker.failUploadFor.has(id)) {
        return jsonResponse({ code: "upload_failed", error: `${id} package mirror timeout` }, 503);
      }
      tracker.uploads.push(id);
      tracker.installedKeys.add(id);
      return jsonResponse({ install_id: `install_${id}`, app: id, version: "1.0.0", digest });
    }
    const agentMatch = url.match(/\/api\/app-installations\/install_([^/]+)\/agent$/);
    if (agentMatch && method === "GET") {
      const key = agentMatch[1];
      return jsonResponse({
        install_id: `install_${key}`,
        digest,
        revision: tracker.boundAgents.has(key) ? 2 : 1,
        stale: false,
        agent: tracker.boundAgents.has(key)
          ? {
              profile_id: "prof_dm_1",
              profile_revision: 1,
              profile: { id: "prof_dm_1", name: "marketer-1", revision: 1, status: "active" },
            }
          : null,
      });
    }
    if (agentMatch && method === "POST") {
      tracker.binds.push(agentMatch[1]);
      tracker.boundAgents.add(agentMatch[1]);
      return jsonResponse({
        install_id: `install_${agentMatch[1]}`,
        digest,
        revision: 2,
        stale: false,
        agent: {
          profile_id: "prof_dm_1",
          profile_revision: 1,
          profile: { id: "prof_dm_1", name: "marketer-1", revision: 1, status: "active" },
        },
      });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  await React.act(async () => {
    await resources.apps.refresh();
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let laterCount = 0;

  await React.act(async () => {
    root.render(
      <NavigationProvider adapter={navAdapter}>
        <HireSheet
          role={role}
          payload={payload}
          alias="marketer-1"
          taken={[]}
          onClose={() => undefined}
          onHired={() => {
            laterCount += 1;
          }}
        />
      </NavigationProvider>,
    );
    await flushUi();
  });

  const modal = () => document.querySelector('[role="dialog"][data-modal="hire"]')!;
  const form = modal().querySelector("#hire-agent-form") as HTMLFormElement;
  await React.act(async () => {
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await flushUi();
  });

  const bulkBtn = modal().querySelector('[data-install-all-primary="true"]') as HTMLButtonElement;
  assert(bulkBtn !== null && bulkBtn.textContent?.includes("Install all primary (2)"), "shows Install all primary (2) button");

  // Run bulk install with accounting failing -> waba succeeds, accounting shows isolated error.
  await React.act(async () => {
    bulkBtn.click();
    await flushUi();
  });

  assertEq(tracker.uploads.join(","), "waba", "waba succeeds during partial bulk failure");
  assertEq(tracker.binds.join(","), "waba", "binds waba cleanly");
  assert(modal().querySelector('[data-companion-done-app="waba"]') !== null, "waba marked Connected ✓");
  const accErr = modal().querySelector('[data-companion-error="accounting"]');
  assert(accErr?.textContent?.includes("accounting package mirror timeout") ?? false, "accounting keeps isolated per-row error");

  // Fix accounting and click single row Install & Bind -> succeeds without duplicating waba.
  tracker.failUploadFor.clear();
  const accBtn = modal().querySelector('[data-companion-action="install-bind"][data-app-key="accounting"]') as HTMLButtonElement;
  await React.act(async () => {
    accBtn.click();
    await flushUi();
  });
  assertEq(tracker.uploads.join(","), "waba,accounting", "retries only failed primary app");
  assertEq(tracker.binds.join(","), "waba,accounting", "binds accounting after install");
  assert(modal().querySelector('[data-companion-done-app="accounting"]') !== null, "accounting now Connected ✓");

  // Click Do this later while optional social-content remains pending -> notifies parent cleanly.
  const laterBtn = modal().querySelector('[data-companion-later="true"]') as HTMLButtonElement;
  assert(laterBtn !== null, "shows Do this later while optional app remains");
  await React.act(async () => {
    laterBtn.click();
    await flushUi(3);
  });
  assertEq(laterCount, 1, "Do this later invokes onHired callback cleanly");

  React.act(() => {
    root.unmount();
  });
  container.remove();
}

/** Persistent reminder banner on hired agent profile clears once primary apps are installed & bound. */
async function testPersistentReminderBanner(navAdapter: NavigationAdapter): Promise<void> {
  resetPrivateSession();
  allowPrivateReads();
  const digest = `sha256:${"ef".repeat(32)}`;
  const profile: HiredProfile = {
    id: "prof_wa_9",
    alias: "whatsapp-cs-1",
    catalogue: "whatsapp-cs",
    model: "inherit",
    role: "WhatsApp CS Agent",
    runtimes: [],
    team_role: "worker",
  };
  const role: AgentRole = {
    id: "whatsapp-cs",
    category: "support",
    title: "WhatsApp CS Agent",
    look: "whatsapp-cs",
    team_role: "worker",
    kind: "apps",
    job: "Replies to customer WhatsApp messages.",
    does: ["Replies to chats"],
    skills: [],
    tools: ["waba"],
    first_tasks: [],
    instructions: "You are WhatsApp CS Agent.",
    recommended_apps: [{ app_key: "waba", access: "draft", default_bind: true }],
  };

  const tracker = {
    wabaInstalled: false,
    wabaBound: false,
    uploadCalls: 0,
    bindCalls: 0,
  };

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    if (url.endsWith("/api/apps")) {
      return jsonResponse({
        apps: tracker.wabaInstalled
          ? [{ name: "waba", title: "WhatsApp Business", project: "main", state: "active", approved: true }]
          : [],
      });
    }
    if (url.includes("/api/app-installations?include_shared=1")) {
      return jsonResponse({
        installations: tracker.wabaInstalled
          ? [{ install_id: "install_waba", name: "waba", version: "1.0.0", digest, state: "active" }]
          : [],
      });
    }
    if (url.endsWith("/api/public-apps/waba") && method === "GET") {
      return jsonResponse({
        ok: true,
        data: {
          app: {
            id: "waba",
            app: "waba",
            title: "WhatsApp Business",
            summary: "WABA",
            version: "1.0.0",
            digest,
            installable: true,
            listing: { publisher: "Cadence" },
          },
        },
      });
    }
    if (url.endsWith("/api/public-apps/waba/versions") && method === "GET") {
      return jsonResponse({
        app_id: "waba",
        app: "waba",
        recommended_version: "1.0.0",
        releases: [
          {
            version: "1.0.0",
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
      tracker.wabaInstalled = true;
      return jsonResponse({ install_id: "install_waba", app: "waba", version: "1.0.0", digest });
    }
    if (url.endsWith("/api/app-installations/install_waba/agent") && method === "GET") {
      return jsonResponse({
        install_id: "install_waba",
        digest,
        revision: 1,
        stale: false,
        agent: tracker.wabaBound
          ? { profile_id: profile.id, profile_revision: 1, profile: { id: profile.id, name: profile.alias, revision: 1, status: "active" } }
          : null,
      });
    }
    if (url.endsWith("/api/app-installations/install_waba/agent") && method === "POST") {
      tracker.bindCalls += 1;
      tracker.wabaBound = true;
      return jsonResponse({
        install_id: "install_waba",
        digest,
        revision: 2,
        stale: false,
        agent: { profile_id: profile.id, profile_revision: 1, profile: { id: profile.id, name: profile.alias, revision: 1, status: "active" } },
      });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  await React.act(async () => {
    await resources.apps.refresh();
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  let root = createRoot(container);

  await React.act(async () => {
    root.render(
      <NavigationProvider adapter={navAdapter}>
        <RecommendedAppsReminder profile={profile} role={role} canManage={true} />
      </NavigationProvider>,
    );
    await flushUi();
  });

  // Missing required app -> shows Install now, clicking installs & binds and clears banner.
  const banner = container.querySelector('[data-recommended-apps-reminder="whatsapp-cs-1"]');
  assert(banner?.textContent?.includes("Missing required app: waba") ?? false, "shows Missing required app banner");
  const installBtn = container.querySelector('[data-reminder-install="waba"]') as HTMLButtonElement;
  assert(installBtn !== null, "offers 1-click Install now button");
  await React.act(async () => {
    installBtn.click();
    await flushUi();
  });
  assertEq(tracker.uploadCalls, 1, "installs waba from reminder banner");
  assertEq(tracker.bindCalls, 1, "binds profile from reminder banner");
  assert(
    container.querySelector('[data-recommended-apps-reminder]') === null,
    "reminder banner clears automatically once installed and bound",
  );

  // Installed but unbound -> shows Set as default AI, clicking binds & clears banner.
  React.act(() => {
    root.unmount();
  });
  tracker.wabaBound = false;
  tracker.uploadCalls = 0;
  tracker.bindCalls = 0;
  await React.act(async () => {
    await resources.apps.refresh();
  });
  root = createRoot(container);
  await React.act(async () => {
    root.render(
      <NavigationProvider adapter={navAdapter}>
        <RecommendedAppsReminder profile={profile} role={role} canManage={true} />
      </NavigationProvider>,
    );
    await flushUi();
  });
  const unboundBanner = container.querySelector('[data-recommended-apps-reminder="whatsapp-cs-1"]');
  assert(unboundBanner?.textContent?.includes("Primary app not bound yet: waba") ?? false, "shows unbound primary app banner");
  const bindBtn = container.querySelector('[data-reminder-bind="waba"]') as HTMLButtonElement;
  assert(bindBtn !== null, "offers 1-click Set as default AI");
  await React.act(async () => {
    bindBtn.click();
    await flushUi();
  });
  assertEq(tracker.uploadCalls, 0, "does not re-upload already installed app");
  assertEq(tracker.bindCalls, 1, "binds existing app from reminder banner");
  assert(
    container.querySelector('[data-recommended-apps-reminder]') === null,
    "unbound banner clears once bound",
  );

  React.act(() => {
    root.unmount();
  });
  container.remove();
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
