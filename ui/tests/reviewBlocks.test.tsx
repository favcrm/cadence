export {};
/**
 * CAD-3020: Generic structured ReviewBlocks for staged approval (`StagedWriteDetail`)
 * and post-approval activity receipt (`RailFeedDrawer`) drawers.
 *
 * Uses 100% synthetic data only.
 */
import type * as HappyDOM from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDOM from "react-dom/client";

declare function require(name: string): any;

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(`reviewBlocks test failed: ${why}`);
}

const cleanText = (el: Element | null): string =>
  el?.textContent?.replace(/[⁨⁩]/g, "").replace(/\s+/g, " ").trim() ?? "";

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDOM;
  const win = new Window({ url: "http://localhost/" });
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
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : (win as unknown as Record<string, unknown>)[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"] as const) {
    Object.defineProperty(globalThis, name, {
      value: (win as unknown as Record<string, (...a: unknown[]) => unknown>)[name].bind(win),
      configurable: true,
    });
  }
  Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module") as { prototype: { require: (id: string) => unknown } };
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.call(this, id);
  };

  const React = require("react") as typeof ReactModule;
  const { createRoot } = require("react-dom/client") as typeof ReactDOM;
  const { LocaleProvider, translateUiText } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { LocaleTextProvider } = require("../src/lib/localeText") as typeof import("../src/lib/localeText");
  const { parseStagedRow } = require("../src/features/decisions/stagedWrite") as typeof import("../src/features/decisions/stagedWrite");
  const { deriveReviewBlocks, parseReviewBlocks } = require("../src/features/decisions/reviewBlockModel") as typeof import("../src/features/decisions/reviewBlockModel");
  const RailFeedDrawer = (require("../src/features/home/RailFeedDrawer") as typeof import("../src/features/home/RailFeedDrawer")).default;
  const StagedWriteDetail = (require("../src/features/decisions/StagedWriteDetail") as typeof import("../src/features/decisions/StagedWriteDetail")).default;
  const { createDecisionsStore } = require("../src/features/decisions/useDecisions") as typeof import("../src/features/decisions/useDecisions");

  const flush = () => React.act(async () => { await new Promise((r) => setTimeout(r, 0)); });

  const makeJournalArgs = (rawTotal: number) => ({
    items: [
      {
        table: "journal_entries",
        record_id: "je-demo-9f2a4c",
        profile: {
          description: "Monthly bank movements (Demo)",
          entity_id: "default",
          entry_date: "2026-11-30",
          entry_ref: "je-demo-9f2a4c",
          period: "2026-11",
          reverses: null,
          source: "manual",
        },
      },
      {
        table: "journal_lines",
        record_id: "je-demo-9f2a4c-001",
        profile: {
          account_code: "4020",
          amount_minor: -4250000,
          base_minor: -4250000,
          contact_id: null,
          currency: "HKD",
          entity_id: "default",
          entry_date: "2026-11-30",
          entry_ref: "je-demo-9f2a4c",
          memo: "Client retainers (Nov batch)",
          period: "2026-11",
        },
      },
      {
        table: "journal_lines",
        record_id: "je-demo-9f2a4c-002",
        profile: {
          account_code: "6100",
          amount_minor: rawTotal === 0 ? 4250000 : 4250000 + rawTotal,
          base_minor: rawTotal === 0 ? 4250000 : 4250000 + rawTotal,
          contact_id: null,
          currency: "HKD",
          entity_id: "default",
          entry_date: "2026-11-30",
          entry_ref: "je-demo-9f2a4c",
          memo: "Office lease settlement",
          period: "2026-11",
        },
      },
    ],
  });

  const makeBatchRow = (id: string, status: "approved" | "pending", rawTotal: number) => ({
    id,
    tool: "app_call",
    status,
    createdAt: Date.now() - 120_000,
    decidedAt: status === "approved" ? Date.now() - 60_000 : null,
    title: "Add 3 records together",
    app: "Accounting",
    target: null,
    changes: [
      { field: "rows.0", label: "Records for journal_entries", kind: "added", after: 1 },
      { field: "rows.1", label: "Records for journal_lines", kind: "added", after: 2 },
      { field: "total.0", label: "Total for je-demo-9f2a4c in journal_lines (2 rows)", kind: "added", after: rawTotal },
    ],
    unchanged_count: 0,
    changes_complete: false,
    reason: "Post November closing entry",
    consent: null,
    effects: ["Adds 3 records together in Accounting."],
    args: JSON.stringify(makeJournalArgs(rawTotal)),
    origin: { via: "cli", kind: "agent", label: "Finance Operator" },
    result: status === "approved" ? { ok: true } : null,
  });

  // 1. Balanced Accounting batch in RailFeedDrawer (post-approval)
  {
    const write = parseStagedRow(makeBatchRow("act-batch-1", "approved", 0));
    assert(write !== null, "balanced batch row parses");
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    await React.act(async () => {
      root.render(
        React.createElement(LocaleProvider, null,
          React.createElement(LocaleTextProvider, { value: (s: string) => translateUiText(s, "en") },
            React.createElement(RailFeedDrawer, {
              target: { kind: "staged_receipt", write },
              readOnly: false,
              onCheckDecision: async () => undefined,
              onReviewDecision: () => {},
              onClose: () => {},
            }),
          ),
        ),
      );
    });
    await flush();

    const drawer = document.querySelector('[data-drawer="feed-detail"]');
    const text = cleanText(drawer);
    assert(drawer?.querySelector('[data-review-blocks="true"]') !== null, "RailFeedDrawer renders ReviewBlocks");
    assert(text.includes("1 Journal entry"), "humanized singular parent table count rendered");
    assert(text.includes("2 Journal lines"), "humanized plural child table count rendered");
    assert(text.includes("Balanced · HKD 0.00"), "balanced badge rendered");
    assert(text.includes("Monthly bank movements (Demo)"), "parent card title rendered");
    assert(text.includes("Shared"), "hoisted Shared context strip rendered");
    assert(text.includes("-42,500.00") && text.includes("42,500.00"), "minor amounts formatted cleanly in major units");
    assert(text.includes("Net total (2 rows)"), "table footer total rendered");
    const headers = Array.from(drawer!.querySelectorAll(".dx-rb-table th")).map((th) => cleanText(th));
    assert(headers.includes("Account Code") && headers.includes("Memo") && headers.includes("Amount (HKD)"), `compact signal columns rendered cleanly (${headers.join(", ")})`);
    assert(!headers.includes("Profile"), "profile wrapper must be unwrapped rather than rendered as a Profile column");
    assert(!text.includes("Records for journal_entries"), "raw flat changes replaced for batch");

    // Expand first table row to inspect all raw fields (including null contact_id & base_minor)
    const firstRow = drawer!.querySelector("tr.dx-rb-data-row") as HTMLElement | null;
    assert(firstRow !== null, "table data row exists");
    await React.act(async () => { firstRow.click(); });
    await flush();
    const expandedText = cleanText(drawer);
    assert(expandedText.includes("contact_id: null") && expandedText.includes("je-demo-9f2a4c-001"), "row drilldown reveals raw fields");

    // Toggle Show all fields on table
    const showAllBtn = Array.from(drawer!.querySelectorAll("button")).find((b) =>
      (b.textContent ?? "").includes("Show all fields") && (b.textContent ?? "").includes("hidden"),
    );
    assert(showAllBtn !== undefined, "Show all fields column toggle exists");
    await React.act(async () => { showAllBtn.click(); });
    await flush();
    assert(cleanText(drawer).includes("Base") && cleanText(drawer).includes("Record Id"), "expanded columns include hidden fields");

    // Toggle Show raw
    const rawBtn = Array.from(drawer!.querySelectorAll("button")).find((b) => (b.textContent ?? "").trim() === "Show raw");
    assert(rawBtn !== undefined, "Show raw button preserved");
    await React.act(async () => { rawBtn.click(); });
    await flush();
    assert(drawer!.querySelector("pre.dx-raw") !== null, "Show raw opens raw JSON");

    await React.act(async () => { root.unmount(); });
    host.remove();
  }

  // 2. Out-of-balance batch renders fail badge + warning inside StagedWriteDetail (pre-approval)
  {
    const write = parseStagedRow(makeBatchRow("act-batch-2", "pending", 24500));
    assert(write !== null, "unbalanced batch row parses");
    const store = createDecisionsStore(null);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    await React.act(async () => {
      root.render(
        React.createElement(LocaleProvider, null,
          React.createElement(LocaleTextProvider, { value: (s: string) => translateUiText(s, "en") },
            React.createElement(StagedWriteDetail, {
              decisions: {
                phase: "ready",
                rows: [write],
                pending: [write],
                decided: [],
                attempts: new Map(),
                externalApprovalReceipts: true,
                approvalRefresh: "idle",
                notice: null,
                failedUnseen: false,
              },
              store,
              queue: [write.id],
              at: 0,
              readOnly: false,
              onAt: () => {},
              onClose: () => {},
            }),
          ),
        ),
      );
    });
    await flush();

    const drawer = document.querySelector('[data-drawer="staged"]');
    const badge = drawer?.querySelector('[data-rb-tone="fail"]') ?? null;
    assert(badge !== null && cleanText(badge).includes("Off by +HKD 245.00"), "imbalance renders fail badge in StagedWriteDetail");
    assert(drawer?.querySelector('[data-review-blocks="true"]') !== null, "StagedWriteDetail renders ReviewBlocks");

    await React.act(async () => { root.unmount(); });
    host.remove();
  }

  // 3. Generic CRM batch (non-accounting, no total.*)
  {
    const crmWrite = parseStagedRow({
      id: "act-crm-1",
      tool: "app_call",
      status: "approved",
      createdAt: Date.now() - 60_000,
      decidedAt: Date.now() - 30_000,
      title: "Add 4 records together",
      app: "CRM",
      target: null,
      changes: [
        { field: "rows.0", label: "Records for import_batches", kind: "added", after: 1 },
        { field: "rows.1", label: "Records for contacts", kind: "added", after: 3 },
      ],
      unchanged_count: 0,
      changes_complete: false,
      reason: "Import webinar leads",
      consent: null,
      effects: [],
      args: JSON.stringify({
        items: [
          { table: "import_batches", record: { record_id: "imp-demo-1", title: "Webinar Leads", owner: "sales-ops", notes: null } },
          { table: "contacts", record: { record_id: "cnt-1", name: "Hannah Lin", company: "Northstar Logistics", stage: "Qualified", annual_value_minor: 2400000, currency: "USD", owner: "sales-ops" } },
          { table: "contacts", record: { record_id: "cnt-2", name: "David Patel", company: "Boreal Robotics", stage: "Discovery", annual_value_minor: 1850000, currency: "USD", owner: "sales-ops" } },
          { table: "contacts", record: { record_id: "cnt-3", name: "Claire Moreau", company: "Kestrel Cloud", stage: "Proposal", annual_value_minor: 4200000, currency: "USD", owner: "sales-ops" } },
        ],
      }),
      origin: { via: "home", kind: "agent", label: "RevOps" },
      result: { ok: true },
    });
    assert(crmWrite !== null, "CRM batch row parses");
    const blocks = deriveReviewBlocks(crmWrite);
    assert(blocks !== null && blocks.length === 3, "CRM batch derives summary + parent card + contacts table");
    const tableBlock = blocks[2];
    assert(tableBlock.kind === "record_table" && tableBlock.heading === "Contacts", "CRM table heading humanized");
    assert(tableBlock.shared.some((f) => f.key === "currency" && f.value === "USD"), "CRM currency hoisted into Shared");
    assert(tableBlock.rows[0].cells.annual_value_minor?.display === "24,000.00", "CRM minor units formatted to USD major");
  }

  // 4. Scalar fallback stays untouched; long prose diff derives full-width text block
  {
    const simpleScalar = parseStagedRow({
      id: "act-scalar",
      tool: "app_call",
      status: "pending",
      createdAt: Date.now() - 10_000,
      decidedAt: null,
      title: "Update Marlow Books",
      app: "CRM",
      target: { kind: "customer", label: "Marlow Books", id: "cus_91" },
      changes: [{ field: "stage", label: "Stage", kind: "changed", before: "Qualified", after: "Proposal sent" }],
      unchanged_count: 1,
      changes_complete: true,
      reason: null,
      consent: null,
      effects: [],
      args: JSON.stringify({ record_id: "cus_91", stage: "Proposal sent" }),
      origin: null,
      result: null,
    });
    assert(simpleScalar !== null && deriveReviewBlocks(simpleScalar) === null, "simple scalar write preserves standard ChangeRow list");

    const proseWrite = parseStagedRow({
      id: "act-prose",
      tool: "app_call",
      status: "pending",
      createdAt: Date.now() - 10_000,
      decidedAt: null,
      title: "Update SOP Note",
      app: "Notes",
      target: { kind: "document", label: "Onboarding SOP", id: "doc_1" },
      changes: [
        {
          field: "body",
          label: "Body",
          kind: "changed",
          before: "Step 1: Verify ID.\nStep 2: Send welcome kit.",
          after: "Step 1: Verify ID and billing entity.\nStep 2: Send welcome kit.\nStep 3: Schedule kickoff call.",
        },
      ],
      unchanged_count: 0,
      changes_complete: true,
      reason: null,
      consent: null,
      effects: [],
      args: JSON.stringify({ record_id: "doc_1" }),
      origin: null,
      result: null,
    });
    const proseBlocks = proseWrite ? deriveReviewBlocks(proseWrite) : null;
    assert(proseBlocks !== null && proseBlocks.some((b) => b.kind === "text" && b.diff === true), "multiline diff derives text diff block");
  }

  // 5. Server-supplied `row.review_blocks` + fail-closed validation + bidi escaping
  {
    const malformed = parseReviewBlocks([{ kind: "unknown_widget", foo: "bar" }]);
    assert(malformed === undefined, "unknown block kind fails closed");

    const serverRow = parseStagedRow({
      id: "act-server-rb",
      tool: "app_call",
      status: "approved",
      createdAt: Date.now() - 10_000,
      decidedAt: Date.now() - 5_000,
      title: "Server Blocks Test",
      app: "Billing",
      target: null,
      changes: [],
      unchanged_count: 0,
      changes_complete: false,
      reason: null,
      consent: null,
      effects: [],
      args: "{}",
      result: { ok: true },
      review_blocks: [
        {
          kind: "summary",
          counts: [{ label: "2 Invoice lines\u202E", count: 2 }],
          badges: [{ label: "Total · USD 500.00", tone: "ok" }],
        },
      ],
    });
    assert(serverRow !== null && serverRow.reviewBlocks?.length === 1, "valid server review_blocks parsed");
    const first = serverRow.reviewBlocks![0];
    assert(first.kind === "summary" && first.counts[0].label.includes("[U+202E]"), "bidi control char escaped visibly in parsed review_blocks");
  }

  console.log("reviewBlocks.test.tsx: all assertions passed");
}

main().catch((err) => {
  console.error(err);
  throw err;
});
