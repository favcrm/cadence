import type * as HappyDom from "happy-dom";
import type * as ReactTypes from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as Locale from "../src/lib/locale";
import type * as Manage from "../src/features/explorer/ManageApp";
import type * as Navigation from "../screen-ui/src/navigation";
import type * as HostNavigation from "../src/ui/hostNavigation";

declare function require(name: string): unknown;
const { Window } = require("happy-dom") as typeof HappyDom;
const win = new Window({ url: "http://localhost/apps/manage/install-accounting" });
for (const [name, value] of Object.entries({
  window: win, document: win.document, Node: win.Node, Element: win.Element, HTMLElement: win.HTMLElement,
  HTMLInputElement: win.HTMLInputElement, HTMLSelectElement: win.HTMLSelectElement, navigator: win.navigator,
  Event: win.Event, location: win.location, history: win.history,
})) Object.defineProperty(globalThis, name, { value, configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
// The CJS test runner cannot load this package's ESM-tagged CJS icon entry.
const loader = require("module") as { prototype: { require: (this: unknown, id: string) => unknown } };
const originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.call(this, id);
};

const React = require("react") as typeof ReactTypes;
const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
const { LocaleProvider, translateUiText } = require("../src/lib/locale") as typeof Locale;
const ManageApp = (require("../src/features/explorer/ManageApp") as typeof Manage).default;
const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof Navigation;
const { hostNavigation } = require("../src/ui/hostNavigation") as typeof HostNavigation;

const installId = "install-accounting";
const path = `/api/app-installations/${installId}`;
const digestA = "sha256:" + "a".repeat(64);
const digestB = "sha256:" + "b".repeat(64);
let install = {
  install_id: installId, title: "Accounting", name: "accounting", version: "0.5.19", summary: "",
  state: "active", approved: true, digest: digestA, catalog_generation: "a",
  files: ["app.md", "screens/main/screens.json"], connection_slots: [], capabilities: null,
  storage_kind: "workspace",
};
const keeper = { id: "keeper", name: "Bookkeeper", status: "active", revision: 1 };
const reviewer = { id: "reviewer", name: "Accounting Reviewer", status: "active", revision: 1 };
const pin = (profile: typeof keeper) => ({ profile_id: profile.id, profile_revision: profile.revision, profile });
const owners = new Map<string, { revision: number; digest: string; profile: typeof keeper | null }>([
  ["owner-a", { revision: 3, digest: digestA, profile: keeper }],
]);
let owner = "owner-a";
let reads = 0;
let unconfirmed = false;
let conflict = false;
const writes: unknown[] = [];
let removePreviewCalls = 0;
let removeCalls = 0;
const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });

globalThis.fetch = async (input, init) => {
  const url = new URL(String(input), win.location.href).pathname;
  if (url === `${path}/remove-preview`) {
    removePreviewCalls += 1;
    return json({ install_id: installId, title: "Accounting", generation: "a", digest: digestA });
  }
  if (url === `${path}/remove`) {
    removeCalls += 1;
    return json({ ok: true });
  }
  if (url === path) return json(install);
  if (url === "/api/app-installations") return json([install]);
  if (url === "/api/app-home") return json({ installations: [{ install_id: installId, attention: { state: "ok" } }] });
  if (url === "/api/agent-profiles") return json({ profiles: [keeper, reviewer, { ...keeper, id: "retired", status: "archived" }] });
  if (url === `${path}/upgrade/check`) return json({ name: "accounting", version: "0.5.20", digest: digestB, structural_diff: { added: [], changed: [], removed: [] } });
  if (url === `${path}/upgrade`) {
    install = { ...install, digest: digestB, version: "0.5.20", catalog_generation: "b" };
    return json(install);
  }
  if (url === `${path}/agent`) {
    const state = owners.get(owner);
    const revision = state?.revision ?? 0;
    const stale = !!state && state.digest !== install.digest;
    if (init?.method !== "POST") {
      reads += 1;
      return json({ install_id: installId, digest: install.digest, revision, stale, agent: !stale && state?.profile ? pin(state.profile) : null, consultations: true });
    }
    const body = JSON.parse(String(init.body));
    writes.push(body);
    if (conflict) {
      conflict = false;
      owners.set(owner, { revision: revision + 1, digest: install.digest, profile: null });
      return json({ error: "conflict" }, 409);
    }
    if (body.expected_digest !== install.digest || body.expected_revision !== revision) return json({ error: "conflict" }, 409);
    const profile = [keeper, reviewer].find(row => row.id === body.profile_id) ?? null;
    owners.set(owner, { revision: revision + 1, digest: install.digest, profile });
    return json({ install_id: installId, digest: install.digest, revision: revision + 1, agent: profile ? pin(unconfirmed ? keeper : profile) : null });
  }
  return json({}, 404);
};

const host = document.createElement("div");
document.body.append(host);
const root = createRoot(host);
const selector = () => host.querySelector<HTMLElement>('section[aria-label="Default app agent"]');
const choice = () => selector()?.querySelector("select");
const save = () => selector()?.querySelector<HTMLButtonElement>('button[type="submit"]');
function assert(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}
async function render(session: string | null, operator = true, hosted = false) {
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null,
      React.createElement(NavigationProvider, { adapter: hostNavigation, children: React.createElement(ManageApp, {
        installId, viewer: { operator, readOnly: !operator }, automaticUpdatesEnabled: false, appAgentSession: session, hosted,
      }) })));
  });
}
const change = (el: HTMLInputElement | HTMLSelectElement | null | undefined, value: string) => React.act(async () => {
  assert(el, "The input is available");
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value")!.set!.call(el, value);
  el.dispatchEvent(new Event(el.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
});
const click = (button: HTMLButtonElement | null | undefined) => React.act(async () => {
  assert(button && !button.disabled, "The action is available");
  button.click();
});
const updateButton = (label: string) => [...host.querySelectorAll("button")].find(button => button.textContent?.trim() === label);

async function main() {
  try {
    await render("owner-a");
    assert(selector()?.textContent?.includes("Current agent: Bookkeeper"), "Screen-only Accounting exposes the current role in Manage");
    assert(
      selector()?.querySelector('[data-app-agent-bound-chip="Bookkeeper"]')?.textContent?.includes("@Bookkeeper"),
      "Bound agent renders clean @name status chip",
    );
    assert(Boolean(updateButton("Remove app…")), "Native Manage shows Remove app button");
    await render("owner-a", true, true);
    assert(!updateButton("Remove app…"), "Hosted Manage hides the unsupported Remove app button");
    assert(!host.textContent?.includes("Remove Accounting"), "Hosted Manage hides the Remove card for non-private apps");
    assert(removePreviewCalls === 0 && removeCalls === 0, "Hosted Manage never calls remove-preview or remove");
    await render("owner-a", true, false);
    assert(!choice()?.querySelector('option[value="retired"]'), "Archived profiles are not offered");
    await change(choice(), "reviewer");
    await change(host.querySelector<HTMLInputElement>(".update-source"), "https://example.test/accounting");
    await click(updateButton("Check update"));
    await click(updateButton("Apply checked update"));
    assert(selector()?.textContent?.includes("The previous selection is no longer current"), "A package update refreshes and invalidates the displayed role");
    assert(choice()?.value === "reviewer" && writes.length === 0, "The unsaved choice survives the upgrade without being sent");

    conflict = true;
    await click(save());
    assert(selector()?.textContent?.includes("Review the current setting before saving again") && choice()?.value === "reviewer", "A CAS refusal refreshes the current setting without discarding the draft");
    assert(JSON.stringify(writes) === JSON.stringify([{ expected_digest: digestB, expected_revision: 3, profile_id: "reviewer" }]), "Only the explicit save writes, against the refreshed digest and revision");

    unconfirmed = true;
    await click(save());
    assert(selector()?.textContent?.includes("The save could not be confirmed") && selector()?.textContent?.includes("Current agent: Accounting Reviewer"), "A mismatched receipt needs a server readback, not a success notice");
    assert(save()?.disabled && Number(writes.length) === 2, "A committed but unconfirmed save is not resent");

    await change(choice(), "keeper");
    owner = "owner-b";
    await render("owner-b");
    assert(selector()?.textContent?.includes("No default agent is selected.") && !choice()?.value, "A new owner sees neither the previous selection nor their draft");
    const allowedReads = reads;
    await render(null);
    assert(!selector() && reads === allowedReads, "A platform operator without a private session does not read or see the setting");
    await render("member", false);
    assert(!selector() && reads === allowedReads, "Members do not read or see the owner setting");

    await testRecommendedSpecialistActions(render, selector, choice, assert);
  } finally {
    await React.act(async () => { root.unmount(); });
    await win.happyDOM.close();
  }
  console.log("Private app agent Manage checks passed");
}

async function testRecommendedSpecialistActions(
  render: (session: string | null, operator?: boolean, hosted?: boolean) => Promise<void>,
  selector: () => HTMLElement | null,
  choice: () => HTMLSelectElement | null | undefined,
  assertFn: (value: unknown, message: string) => void,
) {
  const digest = "sha256:" + "c".repeat(64);
  const tracker = {
    profiles: [
      { id: "keeper", name: "Bookkeeper", status: "active", revision: 1, catalogue: null as string | null },
    ],
    extraAgents: [] as Array<{ alias: string }>,
    boundProfile: null as { id: string; name: string; status: "active"; revision: number } | null,
    revision: 0,
    createCalls: 0,
    failNextBind: true,
    writes: [] as string[],
  };

  globalThis.fetch = async (input, init) => {
    const url = new URL(String(input), win.location.href).pathname;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === path) {
      return json({
        ...install,
        digest,
        name: "accounting",
        title: "Accounting",
      });
    }
    if (url === "/api/app-installations") {
      return json([{ ...install, digest, name: "accounting", title: "Accounting" }]);
    }
    if (url === "/api/app-home") return json({ installations: [{ install_id: installId, attention: { state: "ok" } }] });
    if (url === "/api/agent-roles" && method === "GET") {
      return json({
        categories: [{ id: "finance", label: "Finance" }],
        roles: [
          {
            id: "accountant",
            category: "finance",
            title: "Accountant",
            look: "finance",
            team_role: "worker",
            kind: "apps",
            job: "Reconciles accounting books.",
            does: ["Reconciles entries"],
            skills: [],
            tools: [],
            first_tasks: [],
            instructions: "You are Accountant.",
            recommended_apps: [{ app_key: "accounting", access: "draft", default_bind: true }],
          },
        ],
      });
    }
    if (url === "/api/agents" && method === "GET") {
      return json({ agents: tracker.extraAgents, profiles: [] });
    }
    if (url === "/api/agent-profiles" && method === "GET") {
      return json({ profiles: tracker.profiles });
    }
    if (url === "/api/agent-profiles" && method === "POST") {
      tracker.createCalls += 1;
      const body = JSON.parse(String(init?.body ?? "{}")) as { alias?: string; catalogue?: string };
      const created = {
        id: "prof_acct_new",
        name: body.alias ?? "accountant-1",
        status: "active" as const,
        revision: 1,
        catalogue: body.catalogue ?? "accountant",
      };
      tracker.profiles.push(created);
      return json({
        profile: {
          id: created.id,
          alias: created.name,
          catalogue: created.catalogue,
          model: "inherit",
          role: "Accountant",
          runtimes: [],
          team_role: "worker",
        },
      }, 201);
    }
    if (url === `${path}/agent`) {
      if (method !== "POST") {
        return json({
          install_id: installId,
          digest,
          revision: tracker.revision,
          stale: false,
          agent: tracker.boundProfile ? { profile_id: tracker.boundProfile.id, profile_revision: 1, profile: tracker.boundProfile } : null,
          consultations: true,
        });
      }
      if (tracker.failNextBind) {
        tracker.failNextBind = false;
        return json({ error: "binding temporarily unavailable" }, 503);
      }
      const body = JSON.parse(String(init?.body ?? "{}")) as { profile_id?: string | null };
      tracker.writes.push(String(body.profile_id ?? ""));
      tracker.revision += 1;
      const found = tracker.profiles.find((p) => p.id === body.profile_id) ?? null;
      tracker.boundProfile = found ? { id: found.id, name: found.name, status: "active", revision: 1 } : null;
      return json({
        install_id: installId,
        digest,
        revision: tracker.revision,
        stale: false,
        agent: tracker.boundProfile ? { profile_id: tracker.boundProfile.id, profile_revision: 1, profile: tracker.boundProfile } : null,
      });
    }
    return json({}, 404);
  };

  // 1. Unbound `accounting` with NO matching `accountant` profile -> shows Add & Bind @accountant-1,
  //    preserves created profile on bind failure so retry calls Bind existing without duplicate create.
  await render("owner-spec-1", true, true);
  const card1 = selector()?.querySelector('[data-app-agent-suggestions="accounting"]');
  assertFn(card1 !== null, "Unbound accounting renders recommended specialist card");
  assertFn(choice() !== null, "Manual select switcher remains available below specialist card");
  const createBtn = card1?.querySelector<HTMLButtonElement>('[data-app-agent-action="create-bind"][data-role-id="accountant"]');
  assertFn(createBtn?.textContent?.includes("Add & Bind @accountant-1"), "Offers Add & Bind @accountant-1");

  await React.act(async () => {
    createBtn!.click();
  });
  assertFn(tracker.createCalls === 1, "Creates @accountant-1 profile once");
  assertFn(selector()?.textContent?.includes("Added @accountant-1, but could not bind"), "Reports isolated bind error after profile creation");

  const retryBindBtn = selector()?.querySelector<HTMLButtonElement>('[data-app-agent-action="bind-existing"][data-role-id="accountant"]');
  assertFn(retryBindBtn?.textContent?.includes("Bind existing @accountant-1"), "Switches CTA to Bind existing @accountant-1 on bind error");
  await React.act(async () => {
    retryBindBtn!.click();
  });
  assertFn(tracker.createCalls === 1, "Retry binds without creating duplicate profile");
  assertFn(tracker.writes.join(",") === "prof_acct_new", "Retry binds newly created accountant profile");
  assertFn(
    selector()?.querySelector('[data-app-agent-bound-chip="accountant-1"]') !== null,
    "Renders @accountant-1 bound chip after Add & Bind completes",
  );
  assertFn(
    selector()?.querySelector('[data-app-agent-suggestions]') === null,
    "Hides unbound suggestions card once bound",
  );

  // 2. Unbound `accounting` when matching active profile already exists -> shows Bind existing @{alias}.
  tracker.boundProfile = null;
  tracker.createCalls = 0;
  tracker.writes = [];
  tracker.profiles = [
    { id: "acct_existing", name: "accountant-lead", status: "active", revision: 1, catalogue: "accountant" },
  ];
  await render("owner-spec-2", true, true);
  const bindExistingBtn = selector()?.querySelector<HTMLButtonElement>('[data-app-agent-action="bind-existing"][data-role-id="accountant"]');
  assertFn(bindExistingBtn?.textContent?.includes("Bind existing @accountant-lead"), "Offers 1-click Bind existing @accountant-lead");
  await React.act(async () => {
    bindExistingBtn!.click();
  });
  assertFn(tracker.createCalls === 0, "Bind existing skips createAgentProfile");
  assertFn(tracker.writes.join(",") === "acct_existing", "Binds existing matching profile");
  assertFn(
    selector()?.querySelector('[data-app-agent-bound-chip="accountant-lead"]') !== null,
    "Shows @accountant-lead bound chip after binding existing profile",
  );

  // 3. Non-profile agent alias from /api/agents (`accountant-1`) avoids alias collision -> suggests @accountant-2.
  tracker.boundProfile = null;
  tracker.profiles = [];
  tracker.extraAgents = [{ alias: "accountant-1" }];
  await render("owner-spec-3", true, true);
  const collisionCreateBtn = selector()?.querySelector<HTMLButtonElement>('[data-app-agent-action="create-bind"][data-role-id="accountant"]');
  assertFn(
    collisionCreateBtn?.textContent?.includes("Add & Bind @accountant-2"),
    "Avoids collision with non-profile registered agent alias from /api/agents",
  );

  for (const label of [
    "Binding…",
    "Recommended AI specialist",
    "Connect a specialist role so {app} has a dedicated default AI.",
  ]) {
    assertFn(translateUiText(label, "zh-TW") !== label, `missing zh-TW translation for ${label}`);
  }
}
void main();
