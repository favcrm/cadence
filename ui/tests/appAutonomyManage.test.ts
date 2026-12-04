import type * as HappyDom from "happy-dom";
import type * as ReactTypes from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as Locale from "../src/lib/locale";
import type * as Manage from "../src/features/explorer/ManageApp";
import type * as Navigation from "../screen-ui/src/navigation";
import type * as HostNavigation from "../src/ui/hostNavigation";

declare function require(name: string): unknown;
const { Window } = require("happy-dom") as typeof HappyDom;
const win = new Window({ url: "http://localhost/apps/manage/install-crm" });
for (const [name, value] of Object.entries({
  window: win, document: win.document, Node: win.Node, Element: win.Element, HTMLElement: win.HTMLElement,
  HTMLInputElement: win.HTMLInputElement, HTMLSelectElement: win.HTMLSelectElement, navigator: win.navigator,
  Event: win.Event, location: win.location, history: win.history,
})) Object.defineProperty(globalThis, name, { value, configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

const loader = require("module") as { prototype: { require: (this: unknown, id: string) => unknown } };
const originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.call(this, id);
};

const React = require("react") as typeof ReactTypes;
const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
const { LocaleProvider } = require("../src/lib/locale") as typeof Locale;
const ManageApp = (require("../src/features/explorer/ManageApp") as typeof Manage).default;
const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof Navigation;
const { hostNavigation } = require("../src/ui/hostNavigation") as typeof HostNavigation;

const installId = "install-crm";
const path = `/api/app-installations/${installId}`;
const digestA = "sha256:" + "a".repeat(64);
const install = {
  install_id: installId, title: "CRM", name: "crm", version: "0.9.3", summary: "",
  state: "active", approved: true, digest: digestA, catalog_generation: "a",
  files: ["app.md", "screens/main/screens.json"], connection_slots: [], capabilities: null,
  storage_kind: "workspace",
};

let autonomyState = {
  state: "ok",
  app: "crm",
  read_only: false,
  tier1_auto_apply: false,
  global_read_only: false,
  effective_read_only: false,
  effective_tier1_auto_apply: false,
  revision: 2,
  updated_by: null as string | null,
  updated_at: null as string | null,
};
let autonomyReads = 0;
let autonomyStatus: number | null = null;
let autonomyConflict = false;
const autonomyWrites: { method: string; contentType: string | null; body: unknown }[] = [];

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });

globalThis.fetch = async (input, init) => {
  const url = new URL(String(input), win.location.href).pathname;
  if (url === path) return json(install);
  if (url === "/api/app-installations") return json([install]);
  if (url === "/api/app-home") return json({ installations: [{ install_id: installId, attention: { state: "ok" } }] });
  if (url === "/api/agent-profiles") return json({ profiles: [] });
  if (url === `${path}/agent`) {
    return json({ install_id: installId, digest: install.digest, revision: 0, stale: false, agent: null });
  }
  if (url === "/api/apps/crm/autonomy") {
    if ((init?.method ?? "GET") === "GET") {
      autonomyReads += 1;
      if (autonomyStatus !== null) return json({ error: "refused" }, autonomyStatus);
      return json(autonomyState);
    }
    const headers = new Headers(init?.headers);
    const body = JSON.parse(String(init?.body));
    autonomyWrites.push({ method: init?.method ?? "", contentType: headers.get("Content-Type"), body });
    if (autonomyConflict) {
      autonomyConflict = false;
      autonomyState = { ...autonomyState, revision: autonomyState.revision + 1 };
      return json({ code: "revision_conflict", error: "revision conflict" }, 409);
    }
    if (body.if_rev !== autonomyState.revision) {
      return json({ code: "revision_conflict", error: "revision conflict" }, 409);
    }
    autonomyState = {
      ...autonomyState,
      read_only: body.read_only ?? autonomyState.read_only,
      tier1_auto_apply: body.tier1_auto_apply ?? autonomyState.tier1_auto_apply,
      effective_read_only: body.read_only ?? autonomyState.read_only,
      effective_tier1_auto_apply: (body.tier1_auto_apply ?? autonomyState.tier1_auto_apply) && !(body.read_only ?? autonomyState.read_only),
      revision: autonomyState.revision + 1,
      updated_by: "owner-1",
      updated_at: "2026-12-04T07:00:00.000Z",
    };
    return json(autonomyState);
  }
  return json({}, 404);
};

const host = document.createElement("div");
document.body.append(host);
const root = createRoot(host);

function assert(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

const section = () => host.querySelector<HTMLElement>('section[aria-label="App autonomy"]');
const toggle = (label: string) => section()?.querySelector<HTMLButtonElement>(`button[role="switch"][aria-label="${label}"]`);
const saveButton = () => section()?.querySelector<HTMLButtonElement>('button[type="submit"]');

async function render(session: string | null, operator = true, hosted = true) {
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(NavigationProvider, {
          adapter: hostNavigation,
          children: React.createElement(ManageApp, {
            installId,
            viewer: { operator, readOnly: !operator },
            automaticUpdatesEnabled: false,
            appAgentSession: session,
            hosted,
          }),
        }),
      ),
    );
  });
}

async function main() {
  try {
    // 1. Hosted owner renders controls and saves PUT /api/apps/crm/autonomy with exact Content-Type & if_rev.
    await render("owner-1", true, true);
    assert(section(), "Hosted ManageApp renders App autonomy section");
    assert(toggle("Auto-apply Tier-1 hygiene writes")?.getAttribute("aria-checked") === "false", "Tier-1 switch reflects false");
    assert(toggle("Read-only kill switch")?.getAttribute("aria-checked") === "false", "Read-only switch reflects false");
    assert(saveButton()?.disabled, "Save button starts disabled when clean");

    await React.act(async () => { toggle("Auto-apply Tier-1 hygiene writes")!.click(); });
    assert(!saveButton()?.disabled, "Save button enables on dirty toggle");
    await React.act(async () => { saveButton()!.click(); });

    assert(autonomyWrites.length === 1, "One PUT request sent");
    assert(autonomyWrites[0].method === "PUT", "Uses HTTP PUT");
    assert(autonomyWrites[0].contentType === "application/json", "Exact Content-Type: application/json sent");
    assert(
      JSON.stringify(autonomyWrites[0].body) === JSON.stringify({ read_only: false, tier1_auto_apply: true, if_rev: 2 }),
      `Unexpected autonomy body: ${JSON.stringify(autonomyWrites[0].body)}`,
    );
    assert(section()?.textContent?.includes("Tier-1 auto-apply enabled"), "UI reflects updated effective state");

    // 2. 409 revision conflict displays alert and reloads revision before retrying.
    autonomyConflict = true;
    await React.act(async () => { toggle("Read-only kill switch")!.click(); });
    await React.act(async () => { saveButton()!.click(); });
    assert(section()?.textContent?.includes("Autonomy settings changed on the server"), "409 conflict alerts owner");

    // 3. 403 fails closed without mutable switches.
    autonomyStatus = 403;
    await render("owner-1b", true, true);
    assert(section()?.textContent?.includes("Only a workspace owner"), "403 shows fail-closed owner error");
    assert(!toggle("Read-only kill switch") && !saveButton(), "403 exposes no switches or save controls");

    // 4. 404 hides card quietly for older boards.
    autonomyStatus = 404;
    await render("owner-1c", true, true);
    assert(!section(), "404 hides App autonomy card quietly");

    // 5. Non-operator neither reads nor sees App autonomy settings.
    autonomyStatus = null;
    const readsBefore = autonomyReads;
    await render("member-1", false, true);
    assert(!section() && autonomyReads === readsBefore, "Non-owner does not call or render App autonomy");
  } finally {
    await React.act(async () => { root.unmount(); });
    await win.happyDOM.close();
  }
  console.log("App autonomy ManageApp checks passed");
}

void main();
