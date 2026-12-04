export {};
/**
 * AOS-872: StagedWriteDetail "Always..." standing grant confirmation +
 * auto-approved grant badge + StandingApprovalsCard grant listing/revoke.
 */
import type { DecisionsStore } from "../src/features/decisions/useDecisions";
declare function require(name: string): any;

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement",
    "HTMLSelectElement", "HTMLTextAreaElement", "SVGElement", "navigator",
    "MutationObserver", "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent",
    "location", "history", "sessionStorage", "localStorage",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
  }
  Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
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
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { parseStagedRow } = require("../src/features/decisions/stagedWrite") as typeof import("../src/features/decisions/stagedWrite");
  const StagedWriteDetail = (require("../src/features/decisions/StagedWriteDetail") as typeof import("../src/features/decisions/StagedWriteDetail")).default;
  const { StandingApprovalsCard } = require("../src/features/workspace-apps/StandingApprovalsCard") as typeof import("../src/features/workspace-apps/StandingApprovalsCard");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { createDecisionsStore, useDecisions } = require("../src/features/decisions/useDecisions") as typeof import("../src/features/decisions/useDecisions");

  const realSetTimeout = globalThis.setTimeout;
  const flush = () => React.act(async () => { await new Promise((resolve) => realSetTimeout(resolve, 0)); });
  async function settle(check: () => void) {
    for (let i = 0; i < 150; i++) {
      try { check(); return; } catch { await flush(); }
    }
    check();
  }
  const text = (el: Element | null | undefined) =>
    (el?.textContent ?? "").replace(/[\u2066-\u2069]/g, "").replace(/\s+/g, " ").trim();
  const scope = () => document.body;
  const button = (label: string) =>
    Array.from(scope().querySelectorAll("button")).find((b) => text(b) === label) as HTMLElement | undefined;

  // 1. parseStagedRow checks
  const bankRow = {
    id: "act_bank_1",
    tool: "app_call",
    status: "pending",
    createdAt: Date.now() - 10_000,
    decidedAt: null,
    title: "Import 3 bank statement lines",
    app: "accounting",
    target: { kind: "bank_account", label: "Checking", id: "ba_main" },
    changes: [{ field: "line_count", label: "Lines", kind: "added", after: "3" }],
    unchanged_count: 0,
    changes_complete: true,
    reason: null,
    consent: null,
    effects: [],
    args: JSON.stringify({ bank_account_id: "ba_main", lines: [] }),
    origin: { via: "chat", kind: "agent", label: "Bookkeeper" },
    result: null,
    can_always_grant: true,
    grant_suggestion: {
      app: "accounting",
      operation: "bank.import",
      target_table: "bank_transactions",
      scope: { bank_account_id: "ba_main" },
      max_lines: 500,
      default_ttl_seconds: 86_400,
    },
  };
  const parsedBank = parseStagedRow(bankRow);
  assert(parsedBank?.canAlwaysGrant === true, "canAlwaysGrant parsed");
  assert(parsedBank?.grantSuggestion?.operation === "bank.import", "grantSuggestion operation parsed");

  const journalRow = {
    ...bankRow,
    id: "act_je_1",
    title: "Post journal entry",
    can_always_grant: false,
    grant_suggestion: undefined,
  };
  const parsedJe = parseStagedRow(journalRow);
  assert(!parsedJe?.canAlwaysGrant, "journal row cannot always grant");

  const autoAppliedRow = {
    ...bankRow,
    id: "act_auto_1",
    status: "approved",
    decidedAt: Date.now() - 5_000,
    result: { ok: true, grant_id: "ag_auto_1" },
  };
  const parsedAuto = parseStagedRow(autoAppliedRow);
  assert(parsedAuto?.result?.grantId === "ag_auto_1", "grant_id parsed on result");

  // 2. Mock fetch for StagedWriteDetail + StandingApprovalsCard
  let rows: any[] = [bankRow];
  let approveBody: any = null;
  let grantsList: any[] = [
    {
      id: "ag_1",
      app: "accounting",
      app_install_id: "inst_1",
      app_digest: "sha256:" + "a".repeat(64),
      operation: "bank.import",
      target_table: "bank_transactions",
      scope: { bank_account_id: "ba_main" },
      max_lines: 500,
      max_amount_minor: null,
      expires_at: "2026-12-31T00:00:00.000Z",
      created_at: "2026-12-01T00:00:00.000Z",
      created_by: "usr_owner",
      last_used_at: null,
      revoked_at: null,
      revoked_by: null,
    },
  ];
  const revokedIds: string[] = [];
  const jsonRes = (v: unknown, status = 200) =>
    new Response(JSON.stringify(v), { status, headers: { "Content-Type": "application/json" } });

  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = new URL(String(input), "http://localhost");
    if (url.pathname === "/api/assist/actions") {
      return jsonRes({ actions: rows, external_approval_receipts: true });
    }
    const approveMatch = /^\/api\/assist\/actions\/([^/]+)\/approve$/.exec(url.pathname);
    if (approveMatch && init?.method === "POST") {
      approveBody = init.body ? JSON.parse(String(init.body)) : {};
      const row = rows.find((r) => r.id === approveMatch[1]);
      if (row) {
        row.status = "approved";
        row.decidedAt = Date.now();
        row.result = { ok: true, ...(approveBody.grant ? { grant_id: "ag_created_1" } : {}) };
      }
      return jsonRes({ ok: true });
    }
    if (url.pathname === "/api/apps/accounting/grants" && (!init?.method || init.method === "GET")) {
      return jsonRes({ state: "ok", grants: grantsList });
    }
    const revokeMatch = /^\/api\/apps\/accounting\/grants\/([^/]+)\/revoke$/.exec(url.pathname);
    if (revokeMatch && init?.method === "POST") {
      revokedIds.push(revokeMatch[1]);
      grantsList = grantsList.map((g) =>
        g.id === revokeMatch[1] ? { ...g, revoked_at: "2026-12-04T08:00:00.000Z" } : g,
      );
      return jsonRes({ state: "ok", grant: grantsList.find((g) => g.id === revokeMatch[1]) });
    }
    return jsonRes({});
  }) as typeof fetch;

  function DetailHarness({ store, id }: { store: DecisionsStore; id: string }) {
    const decisions = useDecisions(true, store);
    if (decisions.rows.length === 0) return null;
    return React.createElement(StagedWriteDetail, {
      decisions,
      store,
      queue: [id],
      at: 0,
      readOnly: false,
      onAt: () => {},
      onClose: () => {},
    });
  }

  // Test Always... flow on bankRow
  win.localStorage.setItem("cadence-locale", "en");
  const store1 = createDecisionsStore("conv_bank_1");
  const host = document.createElement("div");
  document.body.append(host);
  let root = createRoot(host);
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(DetailHarness, { store: store1, id: "act_bank_1" }),
      ),
    );
  });
  await settle(() => assert(button("Always…"), "Always... button shown for bank.import"));
  assert(button("Approve") && button("Deny"), "Approve and Deny also shown");

  await React.act(async () => {
    button("Always…")!.dispatchEvent(new win.MouseEvent("click", { bubbles: true, detail: 1 }));
  });
  await settle(() => assert(scope().querySelector("[data-standing-confirm]"), "confirmation box opened"));
  const select = scope().querySelector("[data-standing-ttl]") as HTMLSelectElement;
  assert(select, "TTL select present");
  await React.act(async () => {
    select.value = "604800";
    select.dispatchEvent(new win.Event("change", { bubbles: true }));
  });
  await React.act(async () => {
    button("Confirm standing approval")!.dispatchEvent(new win.MouseEvent("click", { bubbles: true, detail: 1 }));
  });
  await settle(() => assert(approveBody !== null, "approve POST sent"));
  assert(approveBody?.grant?.consent_confirmed === true, "consent_confirmed sent");
  assert(approveBody?.grant?.ttl_seconds === 604_800, "selected 7-day TTL sent");
  assert(approveBody?.grant?.scope?.bank_account_id === "ba_main", "scope sent");
  assert(approveBody?.grant?.max_lines === 500, "max_lines sent");
  await React.act(async () => { root.unmount(); });

  // Test journal entry hides Always... and auto-approved badge shows grant id
  rows = [journalRow];
  const store2 = createDecisionsStore("conv_je_1");
  root = createRoot(host);
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(DetailHarness, { store: store2, id: "act_je_1" }),
      ),
    );
  });
  await settle(() => assert(button("Approve"), "journal Approve button shown"));
  assert(!button("Always…"), "Always... hidden on journal entry");
  await React.act(async () => { root.unmount(); });

  rows = [autoAppliedRow];
  const store3 = createDecisionsStore("conv_auto_1");
  root = createRoot(host);
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(DetailHarness, { store: store3, id: "act_auto_1" }),
      ),
    );
  });
  await settle(() => assert(text(scope()).includes("Auto-approved by grant ag_auto_1"), "auto-approved badge shown"));
  await React.act(async () => { root.unmount(); });

  // Test StandingApprovalsCard list + revoke
  root = createRoot(host);
  await React.act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(StandingApprovalsCard, { app: "accounting", busy: false }),
      ),
    );
  });
  await settle(() => assert(text(host).includes("bank.import") && button("Revoke"), "grant listed with Revoke button"));
  await React.act(async () => {
    button("Revoke")!.dispatchEvent(new win.MouseEvent("click", { bubbles: true, detail: 1 }));
  });
  await settle(() => assert(revokedIds.join(",") === "ag_1" && text(host).includes("No active standing approvals."), "grant revoked and removed from active list"));
  await React.act(async () => { root.unmount(); });
  host.remove();
  console.log("standingApprovals ok");
}

void main();
