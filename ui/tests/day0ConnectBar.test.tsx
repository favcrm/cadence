export {};
/**
 * Day0ConnectBar: renders quick-connect onboarding bar on hosted owner Home
 * when zero enrolled connections exist, adapts to enrollable providers + ?role=,
 * hides once connected/non-hosted/read-only, and persists dismissal per host.
 */
import { streamFixture } from "./streamFixture";
import { assertCondition as assert, installHostedDom, waitForDom } from "./hostedDom.fixture";
import type * as ReactModule from "react";
import type * as ReactDOM from "react-dom/client";
import type * as HomeModule from "../src/features/home/Home";
import type * as Locale from "../src/lib/locale";
import type * as Stores from "../src/lib/resources";

declare function require<T>(name: string): T;

const win = installHostedDom("https://acme.cadencecloud.app/", { stubMarkdown: true });

const React = require<typeof ReactModule>("react");
const { createRoot } = require<typeof ReactDOM>("react-dom/client");
const Home = require<typeof HomeModule>("../src/features/home/Home").default;
const { LocaleProvider } = require<typeof Locale>("../src/lib/locale");
const { resources } = require<typeof Stores>("../src/lib/resources");
const { NavigationProvider } = require<typeof import("../screen-ui/src/navigation")>("../screen-ui/src/navigation");
const { hostNavigation } = require<typeof import("../src/ui/hostNavigation")>("../src/ui/hostNavigation");

const masterPayload = {
  alias: "master",
  identity: { name: null, tone: null, look: "robot", revision: "fixture" },
  provider: "fixture",
  endpoint_kind: "fixture",
  live: true,
  turn: null,
  queue: [],
};

let connectionRows: unknown[] = [
  {
    id: "local:local",
    kind: "builtin",
    provider: "local",
    account: "local",
    status: { adapter_registered: true, descriptor_available: true, custody_available: true },
  },
];

let providerRows: unknown[] = [
  {
    provider: "gmail",
    descriptor: { enrollment_shapes: ["hosted"], capabilities: [] },
    descriptor_available: true,
    manifest_status: "approved",
    reviewed_pin: null,
    reported_pin: null,
    network_checked: false,
    registration_digest: null,
    hosted: { label: "Gmail", tools: [] },
  },
  {
    provider: "googledrive",
    descriptor: { enrollment_shapes: ["hosted"], capabilities: [] },
    descriptor_available: true,
    manifest_status: "approved",
    reviewed_pin: null,
    reported_pin: null,
    network_checked: false,
    registration_digest: null,
    hosted: { label: "Google Drive", tools: [] },
  },
];

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), { status, headers: { "Content-Type": "application/json" } });

globalThis.fetch = async (input, init) => {
  const url = new URL(String(input), "https://acme.cadencecloud.app");
  if (url.pathname.endsWith("/stream")) return streamFixture(url.href, masterPayload as never, init?.signal);
  if (url.pathname === "/api/threads/master") {
    return json({ thread: { id: "home-thread", alias: "master" }, entries: [], more_before: false });
  }
  if (url.pathname === "/api/master/state") return json(masterPayload);
  if (url.pathname === "/api/agents") {
    return json({ daemon: "reachable", agents: [{ alias: "master", state: "running" }], profiles: [], totals: null });
  }
  if (url.pathname === "/api/connections") {
    return json({ connections: connectionRows });
  }
  if (url.pathname === "/api/connection-providers") {
    return json({ providers: providerRows });
  }
  if (url.pathname === "/api/meta") return json({ operator: true, read_only: false, hosted: true });
  return json({});
};

function renderHome(root: ReturnType<typeof createRoot>, opts: { hosted: boolean; readOnly: boolean; wabaHref?: string | null }) {
  return React.act(async () => {
    root.render(
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(
          LocaleProvider,
          null,
          React.createElement(Home, {
            readOnly: opts.readOnly,
            hosted: opts.hosted,
            operator: true,
            overview: resources.overview.get(),
            onOpenIssue: () => undefined,
            onOpenDecision: () => undefined,
            permissionsHref: "/settings/permissions",
            resolveAppPath: () => null,
            workspaceEmpty: true,
            wabaHref: opts.wabaHref ?? null,
          }),
        ),
      }),
    );
  });
}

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
    await resources.connectionsSummary.refresh();
    await resources.connectionProviders.refresh();
  });

  // 1. Hosted owner Home with zero enrolled connections -> renders Day0ConnectBar
  await renderHome(root, { hosted: true, readOnly: false });
  await waitForDom(
    React.act,
    host,
    () => host.querySelector("[data-day0-connect]") !== null,
    "renders Day0ConnectBar when zero enrolled connections exist",
  );

  const actionHrefs = [...host.querySelectorAll<HTMLAnchorElement>("[data-connect-action]")].map((a) => ({
    key: a.getAttribute("data-connect-action"),
    href: a.getAttribute("href"),
  }));
  assert(actionHrefs[0]?.key === "whatsapp", `default first action should be whatsapp, got ${actionHrefs[0]?.key}`);
  assert(actionHrefs[0]?.href === "/apps/explore", `default whatsapp href should fallback to /apps/explore, got ${actionHrefs[0]?.href}`);
  assert(
    actionHrefs.some((a) => a.key === "email" && a.href === "/settings/connections/new/gmail"),
    "includes dynamic Gmail provider link when gmail is enrollable",
  );
  assert(
    actionHrefs.some((a) => a.key === "calendar_or_drive" && a.href === "/settings/connections/new/googledrive"),
    "includes Google Drive fallback when googlecalendar is absent",
  );

  // 2. Installed wabaHref links WhatsApp directly to ?waba=connection
  await renderHome(root, { hosted: true, readOnly: false, wabaHref: "/apps/whatsapp?waba=connection" });
  assert(
    host.querySelector<HTMLAnchorElement>('[data-connect-action="whatsapp"]')?.getAttribute("href") === "/apps/whatsapp?waba=connection",
    "links WhatsApp to installed ?waba=connection route when present",
  );

  // 3. ?role=bookkeeper reorders Email ahead of WhatsApp
  win.history.replaceState({}, "", "/?role=bookkeeper");
  await renderHome(root, { hosted: true, readOnly: false });
  const bookkeeperOrder = [...host.querySelectorAll<HTMLAnchorElement>("[data-connect-action]")].map((a) =>
    a.getAttribute("data-connect-action"),
  );
  assert(
    bookkeeperOrder[0] === "email" && bookkeeperOrder[1] === "calendar_or_drive",
    `expected email first for bookkeeper role, got ${bookkeeperOrder.join(",")}`,
  );
  win.history.replaceState({}, "", "/");

  // 4. Hides on non-hosted and readOnly boards
  await renderHome(root, { hosted: false, readOnly: false });
  assert(host.querySelector("[data-day0-connect]") === null, "hides on non-hosted boards");

  await renderHome(root, { hosted: true, readOnly: true });
  assert(host.querySelector("[data-day0-connect]") === null, "hides on read-only boards");

  // 5. Hides when an enrolled connection exists
  connectionRows = [
    ...connectionRows,
    {
      id: "conn_gmail_1",
      kind: "enrolled",
      provider: "gmail",
      account: "owner@acme.hk",
      status: { adapter_registered: true, descriptor_available: true, custody_available: true, manifest_status: "approved" },
    },
  ];
  await React.act(async () => {
    await resources.connectionsSummary.refresh();
  });
  await renderHome(root, { hosted: true, readOnly: false });
  assert(host.querySelector("[data-day0-connect]") === null, "hides when an enrolled connection exists");

  // 6. Dismiss persists in localStorage
  connectionRows = [connectionRows[0]];
  await React.act(async () => {
    await resources.connectionsSummary.refresh();
  });
  await renderHome(root, { hosted: true, readOnly: false });
  await waitForDom(
    React.act,
    host,
    () => host.querySelector("[data-day0-connect]") !== null,
    "re-appears when enrolled connections return to 0",
  );
  const dismissBtn = host.querySelector<HTMLButtonElement>('[data-day0-connect] button[aria-label="Dismiss"]');
  assert(dismissBtn !== null, "dismiss button exists");
  await React.act(async () => {
    dismissBtn.click();
  });
  assert(host.querySelector("[data-day0-connect]") === null, "hides immediately after dismiss");
  assert(
    win.localStorage.getItem("cadence-day0-connect-dismissed:acme.cadencecloud.app") === "1",
    "persists dismissal in localStorage per host",
  );

  await React.act(async () => root.unmount());
  host.remove();
  console.log("day0ConnectBar checks passed");
}

declare const process: { exit: (code?: number) => void };
main().then(
  () => process.exit(0),
  (e) => {
    console.error(e);
    process.exit(1);
  },
);
