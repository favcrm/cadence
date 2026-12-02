/**
 * CAD-2968 acceptance checks:
 *  - Hosted ConnectionsIndex loads `/api/connections?view=summary` and
 *    `/api/connections/mcp?details=false`, skipping `/api/connection-providers`
 *    on initial index render.
 *  - Clicking a hosted connection row opens the detail drawer immediately with
 *    "Loading tools…" while `GET /api/connections/:id` hydrates the tools, and
 *    falls back cleanly when `:id` returns 404 (older server).
 *  - Clicking a Custom MCP summary row (`tools === undefined`) opens the
 *    inspect drawer with "Loading tools…" and hydrates via `customMcpList(true)`.
 *  - Native ConnectionsIndex (`hostedBoard: false`) continues calling
 *    `/api/connections` with zero query params and loads `/api/connection-providers`.
 */
declare function require(name: string): any;
import type { act as reactAct } from "react";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`assert: ${msg}`);
}
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
let act: typeof reactAct;
async function settle(fn: () => void, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    try {
      fn();
      return;
    } catch (e) {
      if (Date.now() > end) throw e;
      await act(async () => sleep(25));
    }
  }
}

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/settings/connections" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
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
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  act = React.act;
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { default: ConnectionsView } = require("../src/features/settings/Connections") as typeof import("../src/features/settings/Connections");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
  const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");

  const Connections = (props: import("react").ComponentProps<typeof ConnectionsView>) =>
    React.createElement(
      LocaleProvider,
      null,
      React.createElement(NavigationProvider, {
        adapter: hostNavigation,
        children: React.createElement(ConnectionsView, props),
      }),
    );

  const summaryGsc = {
    id: "con_gsc_1",
    provider: "google_search_console",
    account: "sc-domain:example.test",
    kind: "enrolled",
    revision: null,
    registration_digest: null,
    scopes: [],
    status: {
      adapter_registered: true,
      descriptor_available: true,
      custody_available: true,
      manifest_status: "matched",
      reviewed_pin: "hosted-connect/1",
      reported_pin: "hosted-connect/1",
      execution_authority: true,
      network_checked: false,
    },
    hosted: {
      label: "Google Search Console",
      visibility: "shared",
      connected_by_you: true,
      connected_at: 1700000000000,
      last_used_at: null,
      can_change_visibility: true,
      tools: [],
    },
  };

  const summaryLegacy = {
    id: "con_legacy_1",
    provider: "googledrive",
    account: "owner@example.test",
    kind: "enrolled",
    revision: null,
    registration_digest: null,
    scopes: [],
    status: { ...summaryGsc.status },
    hosted: {
      label: "Google Drive",
      visibility: "shared",
      connected_by_you: true,
      connected_at: 1700000000000,
      last_used_at: null,
      can_change_visibility: true,
      tools: [],
    },
  };

  const mcpSummary = {
    id: "mcp_docs_1",
    name: "Workspace Docs",
    endpoint_host: "docs.example.test",
    endpoint_url: "https://docs.example.test/mcp",
    visibility: "shared",
    auth_kind: "bearer",
    status: "active",
    oauth_scopes: [],
    snapshot_revision: 1,
    pending_revision: null,
    server_name: "Docs MCP",
    server_version: "1.0.0",
    server_instructions_digest: null,
    has_server_instructions: false,
    instructions_drifted: false,
    has_agent_guide: false,
    agent_guide_source: null,
    last_synced_at: 1700000000000,
    last_checked_at: null,
    last_check_outcome: null,
    last_used_at: null,
    created_at: 1700000000000,
    updated_at: 1700000000000,
    tools_summary: { total: 1, off: 0, approval: 0, read: 1, drifted: 0 },
  };

  const mcpFull = {
    ...mcpSummary,
    tools: [
      {
        tool_name: "search_docs",
        mode: "read",
        drifted: false,
        pending_change: null,
        pending_description: null,
        description: "Search internal docs",
        input_schema: { type: "object", properties: {} },
        annotations: { readOnlyHint: true },
        pending_annotations: null,
      },
    ],
    server_instructions: null,
    pending_server_instructions: null,
    agent_guide_md: null,
  };

  let requests: string[] = [];
  let holdSummary = false;
  let releaseSummary: (() => void) | null = null;
  let releaseDetail: (() => void) | null = null;
  let releaseMcpFull: (() => void) | null = null;
  const jsonRes = (body: unknown, status = 200) =>
    new Response(JSON.stringify(body), {
      status,
      headers: { "Content-Type": "application/json" },
    });

  globalThis.fetch = (async (input: unknown) => {
    const raw = String(input);
    const url = new URL(raw, "http://localhost");
    const pathWithQuery = `${url.pathname}${url.search}`;
    requests.push(pathWithQuery);

    if (url.pathname === "/api/connections") {
      if (url.searchParams.get("view") === "summary" && holdSummary) {
        await new Promise<void>((resolve) => {
          releaseSummary = resolve;
        });
      }
      return jsonRes({ connections: [summaryGsc, summaryLegacy] });
    }
    if (url.pathname === "/api/connections/con_gsc_1") {
      await new Promise<void>((resolve) => {
        releaseDetail = resolve;
      });
      return jsonRes({
        connection: {
          ...summaryGsc,
          hosted: {
            ...summaryGsc.hosted,
            tools: [{ slug: "search_console_report", label: "Search Console: report", effect: "read" }],
          },
        },
      });
    }
    if (url.pathname === "/api/connections/con_gsc_1/sites") {
      return jsonRes({ sites: [{ site_url: "sc-domain:example.test", permission_level: "siteOwner" }], selected: null });
    }
    if (url.pathname === "/api/connections/con_legacy_1") {
      return jsonRes({ error: { code: "not_found", message: "Unknown connection." } }, 404);
    }
    if (url.pathname === "/api/connections/mcp") {
      if (url.searchParams.get("details") === "false") {
        return jsonRes({ connections: [mcpSummary] });
      }
      await new Promise<void>((resolve) => {
        releaseMcpFull = resolve;
      });
      return jsonRes({ connections: [mcpFull] });
    }
    if (url.pathname === "/api/connections/temp-channels") {
      return jsonRes({ channels: [], total: 0, counts: { all: 0, open: 0, needs_human: 0, ended: 0 } });
    }
    if (url.pathname === "/api/connection-providers") {
      return jsonRes({ providers: [] });
    }
    if (url.pathname.endsWith("/policy")) {
      return jsonRes({
        policy: {
          connection_id: "con_gsc_1",
          provider: "google_search_console",
          visibility: "shared",
          owner_user_id: null,
          is_default: false,
          write_mode: "ask_approval",
          allow_external_triggers: false,
          allowed_agents: [],
          policy_revision: 0,
          updated: 0,
          updated_at: 0,
        },
      });
    }
    return jsonRes({ error: { code: "not_found" } }, 404);
  }) as typeof fetch;

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const text = () => document.body.textContent ?? "";

  // 1. Hosted mode: summary-first index, deferred detail, no eager connection-providers.
  holdSummary = true;
  act(() => {
    root.render(
      React.createElement(Connections, {
        hostedBoard: true,
        viewer: { operator: true, readOnly: false },
      }),
    );
  });

  await settle(() => {
    assert(requests.includes("/api/connections?view=summary"), "hosted index starts ?view=summary");
    assert(
      requests.includes("/api/connections/temp-channels?limit=1"),
      "hosted index fetches temp-channels in parallel while summary is pending",
    );
    assert(releaseSummary !== null, "summary request is still in flight");
  });
  holdSummary = false;
  await act(async () => {
    (releaseSummary as (() => void) | null)?.();
  });
  releaseSummary = null;

  await settle(() => {
    assert(text().includes("Google Search Console"), "GSC row renders from summary");
    assert(text().includes("Workspace Docs"), "Custom MCP row renders from summary");
  });

  assert(requests.includes("/api/connections?view=summary"), "hosted index fetches ?view=summary");
  assert(requests.includes("/api/connections/mcp?details=false"), "hosted index fetches mcp?details=false");
  assert(!requests.some((r) => r.startsWith("/api/connection-providers")), "hosted index skips /api/connection-providers");
  assert(!text().includes("loading services"), "hosted index does not show loading services gate");

  // Open GSC drawer: shows Loading tools... immediately while GET /api/connections/con_gsc_1 is in flight.
  const gscBtn = host.querySelector('[data-record-id="con_gsc_1"]') as HTMLButtonElement | null;
  assert(gscBtn, "GSC row button exists");
  act(() => {
    gscBtn!.click();
  });

  await settle(() => {
    assert(releaseDetail !== null, "drawer triggers GET /api/connections/con_gsc_1");
    assert(text().includes("Loading tools…"), "drawer shows Loading tools… before detail arrives");
  });

  await act(async () => {
    releaseDetail?.();
  });

  await settle(() => {
    assert(text().includes("Search Console: report"), "drawer renders hydrated tool once detail arrives");
  });

  // Close drawer, open legacy 404 connection: falls back cleanly without breaking.
  const closeGsc = document.querySelector('button[aria-label^="Close"]') as HTMLButtonElement | null;
  assert(closeGsc, "drawer Close button exists");
  act(() => {
    closeGsc!.click();
  });

  const legacyBtn = host.querySelector('[data-record-id="con_legacy_1"]') as HTMLButtonElement | null;
  assert(legacyBtn, "legacy row button exists");
  act(() => {
    legacyBtn!.click();
  });

  await settle(() => {
    assert(text().includes("No tools are available for this account right now."), "404 detail falls back to snapshot row cleanly");
  });

  const closeLegacy = document.querySelector('button[aria-label^="Close"]') as HTMLButtonElement | null;
  assert(closeLegacy, "legacy drawer Close button exists");
  act(() => {
    closeLegacy!.click();
  });

  // Open Custom MCP summary row: shows Loading tools… immediately, fetches details=true, then renders search_docs.
  const mcpBtn = Array.from(host.querySelectorAll("button.settings-row")).find((el) =>
    (el.textContent ?? "").includes("Workspace Docs"),
  ) as HTMLButtonElement | undefined;
  assert(mcpBtn, "Custom MCP row button exists");
  act(() => {
    mcpBtn!.click();
  });

  await settle(() => {
    assert(releaseMcpFull !== null, "Custom MCP drawer triggers full customMcpList(true)");
    assert(text().includes("Loading tools…"), "Custom MCP drawer shows Loading tools… before hydration");
  });

  await act(async () => {
    releaseMcpFull?.();
  });

  await settle(() => {
    assert(text().includes("search_docs"), "Custom MCP drawer renders hydrated tools");
  });

  await act(async () => {
    root.unmount();
  });

  // 2. Native mode: still calls /api/connections with ZERO query params and loads /api/connection-providers.
  requests = [];
  resources.connections.reset();
  resources.connectionProviders.reset();
  const root2 = createRoot(host);

  act(() => {
    root2.render(
      React.createElement(Connections, {
        hostedBoard: false,
        viewer: { operator: true, readOnly: false },
      }),
    );
  });

  await settle(() => {
    assert(requests.includes("/api/connections"), "native index calls /api/connections without query params");
    assert(!requests.includes("/api/connections?view=summary"), "native index never passes ?view=summary");
    assert(requests.includes("/api/connection-providers"), "native index loads /api/connection-providers");
  });

  await act(async () => {
    root2.unmount();
  });

  console.log("connections fast load checks passed");
}

void main();
