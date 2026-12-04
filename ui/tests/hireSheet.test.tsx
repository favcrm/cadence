import { Window } from "happy-dom";

const win = new Window({ url: "http://127.0.0.1/" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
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
import { NavigationProvider, type NavigationAdapter } from "../screen-ui/src/navigation";
import { resources } from "../src/lib/resources";
import type { AgentRole, AgentRolesPayload } from "../src/lib/types";

declare const process: { exit(code?: number): never };

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`hireSheet: ${msg}`);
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
  console.log("hireSheet checks passed");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
