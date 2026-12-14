import { Window } from "happy-dom";

declare function require(name: string): any;
declare const process: { exit(code?: number): never };
export {};

const win = new Window({ url: "http://localhost/", settings: { disableIframePageLoading: true } });
for (const name of [
  "window",
  "document",
  "location",
  "Node",
  "Element",
  "HTMLElement",
  "HTMLInputElement",
  "HTMLButtonElement",
  "HTMLTextAreaElement",
  "HTMLSelectElement",
  "HTMLIFrameElement",
  "SVGElement",
  "navigator",
  "MutationObserver",
  "ResizeObserver",
  "KeyboardEvent",
  "MouseEvent",
  "PointerEvent",
  "Event",
  "CustomEvent",
  "DOMRect",
  "localStorage",
  "CSS",
]) {
  if ((win as any)[name] !== undefined) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : (win as any)[name],
      configurable: true,
      writable: true,
    });
  }
}
for (const name of ["addEventListener", "removeEventListener", "dispatchEvent", "requestAnimationFrame", "cancelAnimationFrame", "getSelection"]) {
  Object.defineProperty(globalThis, name, { value: (win as any)[name].bind(win), configurable: true, writable: true });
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

import React from "react";
import { createRoot } from "react-dom/client";
import CanvasDrawer from "../src/features/canvas/CanvasDrawer";
import { askLabel } from "../src/features/canvas/askRefs";
import {
  defaultBaseVersion,
  diffArtifactText,
  isComparableArtifactKind,
  isTextCompareKind,
} from "../src/features/canvas/artifactCompare";
import { feedCanvas, openArtifact, resetCanvas } from "../src/features/canvas/canvasStore";
import { composerDraftState, setComposerContent } from "../src/features/app-shell/chat/composerStore";
import StagedWriteDetail from "../src/features/decisions/StagedWriteDetail";
import { bulkEligibility, partitionGroupQueue, summarizeWriteDelta } from "../src/features/decisions/stagedBatchSelect";
import { parseStagedRow, type StagedWrite } from "../src/features/decisions/stagedWrite";
import { createDecisionsStore, type DecideResult, type DecisionsState, type DecisionsStore, type Verb } from "../src/features/decisions/useDecisions";
import { EnsureLocaleProvider } from "../src/lib/locale";
import { allowPrivateReads } from "../src/lib/privateSession";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

const settle = async () => {
  await React.act(async () => {
    for (let i = 0; i < 40; i += 1) await Promise.resolve();
  });
};

const click = async (el: Element | null) => {
  assert(el instanceof HTMLElement, "expected clickable element");
  await React.act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  await settle();
};

const txt = (node: Element | null | undefined) => (node?.textContent ?? "").replace(/\s+/g, " ").trim();

async function runUnitTests() {
  // 1. Artifact compare helpers
  assert(isComparableArtifactKind("md") && isComparableArtifactKind("csv") && isComparableArtifactKind("html") && isComparableArtifactKind("image"), "comparable kinds include md/csv/html/image");
  assert(!isComparableArtifactKind("pdf") && !isComparableArtifactKind("docx") && !isComparableArtifactKind("xlsx") && !isComparableArtifactKind("pptx"), "non-comparable kinds excluded");
  assert(isTextCompareKind("md") && isTextCompareKind("csv"), "md and csv support text diff/split");
  assert(!isTextCompareKind("html") && !isTextCompareKind("image"), "html and image are split-only");

  assert(defaultBaseVersion([1, 2, 3], 3) === 2, "nearest older version chosen for v3");
  assert(defaultBaseVersion([1, 2, 3], 2) === 1, "nearest older version chosen for v2");
  assert(defaultBaseVersion([1, 2, 3], 1) === 2, "smallest newer version chosen when inspecting v1");
  assert(defaultBaseVersion([1], 1) === null, "single version yields null baseline");

  const emptyDiff = diffArtifactText("alpha\nbeta\n", "alpha\nbeta\n");
  assert(emptyDiff.addedCount === 0 && emptyDiff.removedCount === 0 && emptyDiff.entries.length === 0, "identical text yields zero diff");

  const lineDiff = diffArtifactText(
    "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nold tail\n",
    "line 1\nline 2\nline 3 changed\nline 4\nline 5\nline 6\nline 7\nline 8\nnew tail\nextra line\n",
  );
  assert(lineDiff.addedCount === 3 && lineDiff.removedCount === 2, `unexpected diff counts +${lineDiff.addedCount}/-${lineDiff.removedCount}`);
  assert(lineDiff.entries.some((e) => e.kind === "added" && e.text === "line 3 changed"), "records added line");
  assert(lineDiff.entries.some((e) => e.kind === "removed" && e.text === "old tail"), "records removed line");

  // 2. Bulk eligibility fail-closed checks
  const makeRow = (overrides: Record<string, unknown>): StagedWrite => {
    const parsed = parseStagedRow({
      id: "w_default",
      tool: "app_call",
      status: "pending",
      createdAt: 1_796_000_000_000,
      decidedAt: null,
      title: "Update lead score",
      app: "CRM",
      changes_complete: true,
      changes: [{ field: "score", label: "Lead score", kind: "changed", before: "60", after: "85" }],
      ...overrides,
    });
    assert(parsed !== null, "fixture row must parse");
    return parsed;
  };

  assert(bulkEligibility(makeRow({ id: "safe1" }), true).eligible === true, "safe app_call eligible");
  assert(
    bulkEligibility(
      makeRow({
        id: "safe_knowledge_create",
        tool: "agent_knowledge_propose_write",
        input: { profile_id: "ap_support", filename: "faq.md", content: "# FAQ" },
        changes: [{ field: "knowledge", label: "faq.md", kind: "added", after: "# FAQ" }],
      }),
      true,
    ).eligible === true,
    "non-conflicting knowledge create is eligible",
  );
  assert(
    bulkEligibility(
      makeRow({
        id: "ext1",
        tool: "connected_effect",
        input: {
          slug: "gmail-send",
          toolkit: "gmail",
          account: "sales@acme.test",
          connection_id: "conn_1",
          effect: "send",
          args: JSON.stringify({ to: "bob@example.com", subject: "Hi" }),
        },
      }),
      true,
    ).eligible === false,
    "connected_effect excluded",
  );
  assert(
    bulkEligibility(
      makeRow({
        id: "mcp1",
        tool: "custom_mcp_effect",
        input: {
          connection_id: "mcp_1",
          connection_name: "Linear",
          endpoint_host: "api.linear.app",
          tool: "create_issue",
          snapshot_revision: 1,
          args: JSON.stringify({ title: "Track bug" }),
        },
      }),
      true,
    ).eligible === false,
    "custom_mcp_effect excluded",
  );
  assert(bulkEligibility(makeRow({ id: "inc1", changes_complete: false }), true).eligible === false, "incomplete summary excluded");
  assert(
    bulkEligibility(
      makeRow({
        id: "rem1",
        changes: [{ field: "email", label: "Email", kind: "removed", before: "a@b.com", after: null }],
      }),
      true,
    ).eligible === false,
    "removed field excluded",
  );
  assert(
    bulkEligibility(
      makeRow({
        id: "conf1",
        tool: "agent_knowledge_propose_write",
        input: { profile_id: "ap_support", filename: "hours.md", content: "8-8", before_content: "9-5" },
        changes: [{ field: "knowledge", label: "hours.md", kind: "changed", before: "9-5", after: "8-8" }],
      }),
      true,
    ).eligible === false,
    "knowledge conflict excluded",
  );
  assert(
    bulkEligibility(
      makeRow({
        id: "remprop1",
        tool: "reminder_propose",
        input: { text: "Ping", timezone: "UTC", at: "2030-01-01T10:00:00Z" },
      }),
      true,
    ).eligible === false,
    "reminder excluded",
  );
  assert(
    bulkEligibility(
      makeRow({
        id: "share1",
        tool: "share_request",
        input: {
          request_id: "sr_0123456789abcdef0123456789abcdef",
          requester: "Sam",
          app: "crm",
          app_label: "CRM",
          view: "pipeline",
          view_label: "Pipeline",
          params: "",
          requested_at: "2030-01-01T00:00:00Z",
        },
      }),
      true,
    ).eligible === false,
    "share_request excluded",
  );
  assert(
    bulkEligibility(
      makeRow({
        id: "access1",
        tool: "access_request",
        input: {
          request_id: "ar_0123456789abcdef0123456789abcdef",
          requester: "Sam",
          kind: "project",
          target: "prj_1",
          target_label: "Core",
          requested_scope: "project_member",
          requested_at: "2030-01-01T00:00:00Z",
        },
      }),
      true,
    ).eligible === false,
    "access_request excluded",
  );
  assert(
    bulkEligibility(
      makeRow({
        id: "prof1",
        tool: "agent_profile_propose_create",
        input: { alias: "triage", name: "Triage Bot", role: "Support", description: "Routes inbox" },
      }),
      true,
    ).eligible === false,
    "agent_profile_propose_create excluded",
  );
  assert(bulkEligibility(makeRow({ id: "decided1", status: "approved" }), true).eligible === false, "non-pending excluded");
}

async function runCanvasCompareTests() {
  allowPrivateReads();
  resetCanvas();

  const fetchedUrls: string[] = [];
  const artifacts: Record<string, { body: string | Uint8Array; mime: string }> = {
    "art-md1:1": { body: "# Q3 Brief\nTarget: $10k\nOwner: Sam\n", mime: "text/markdown" },
    "art-md1:2": { body: "# Q3 Brief\nTarget: $18k\nOwner: Sam\nChannel: Organic\n", mime: "text/markdown" },
    "art-pdf1:1": { body: "%PDF-1.4 v1", mime: "application/pdf" },
    "art-pdf1:2": { body: "%PDF-1.4 v2", mime: "application/pdf" },
    "art-html1:1": { body: "<h1>Draft v1</h1>", mime: "text/html" },
    "art-html1:2": { body: "<h1>Draft v2</h1><script>evil()</script>", mime: "text/html" },
    "art-img1:1": { body: new Uint8Array([137, 80, 78, 71, 1, 2]), mime: "image/png" },
    "art-img1:2": { body: new Uint8Array([137, 80, 78, 71, 3, 4, 5, 6]), mime: "image/png" },
  };

  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const url = typeof input === "string" ? input : input.toString();
    fetchedUrls.push(url);
    const m = /\/api\/artifacts\/([^/]+)\/(\d+)/.exec(url);
    const key = m ? `${decodeURIComponent(m[1]!)}:${m[2]!}` : "";
    const entry = artifacts[key];
    if (!entry) return new Response("not found", { status: 404 });
    return new Response(entry.body as any, { status: 200, headers: { "Content-Type": entry.mime } });
  }) as typeof fetch;

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const cards = [
    { id: "art-md1", kind: "md" as const, title: "Campaign Brief", version: 1, bytes: 32 },
    { id: "art-md1", kind: "md" as const, title: "Campaign Brief", version: 2, bytes: 50 },
    { id: "art-pdf1", kind: "pdf" as const, title: "Audit PDF", version: 1, bytes: 11 },
    { id: "art-pdf1", kind: "pdf" as const, title: "Audit PDF", version: 2, bytes: 11 },
    { id: "art-html1", kind: "html" as const, title: "Promo Card", version: 1, bytes: 17 },
    { id: "art-html1", kind: "html" as const, title: "Promo Card", version: 2, bytes: 42 },
    { id: "art-img1", kind: "image" as const, title: "Hero Shot", version: 1, bytes: 6 },
    { id: "art-img1", kind: "image" as const, title: "Hero Shot", version: 2, bytes: 8 },
    { id: "art-single", kind: "md" as const, title: "One Version", version: 1, bytes: 10 },
  ];

  feedCanvas({
    conversation: "conv-compare",
    surface: "home",
    composerKey: "conv-compare",
    working: null,
    turn: null,
    cards: cards.map((ref) => ({
      key: `${ref.id}@${ref.version}`,
      ref,
      live: false,
      operatorTurn: true,
      turn: null,
    })),
  });

  await React.act(async () => {
    root.render(React.createElement(EnsureLocaleProvider, null, React.createElement(CanvasDrawer)));
  });
  await settle();

  await React.act(async () => {
    openArtifact({ id: "art-single", kind: "md", title: "One Version", version: 1 });
  });
  await settle();
  assert(document.querySelector("[data-canvas-compare-toggle]") === null, "single-version artifact has no Compare button");

  // Multi-version PDF -> no Compare button
  await React.act(async () => {
    openArtifact({ id: "art-pdf1", kind: "pdf", title: "Audit PDF", version: 2 });
  });
  await settle();
  assert(document.querySelector("[data-canvas-compare-toggle]") === null, "pdf artifact has no Compare button");

  // Multi-version Markdown -> Compare present, lazy baseline (v1 NOT fetched yet)
  fetchedUrls.length = 0;
  await React.act(async () => {
    openArtifact({ id: "art-md1", kind: "md", title: "Campaign Brief", version: 2 });
  });
  await settle();
  const toggleBtn = document.querySelector("[data-canvas-compare-toggle]");
  assert(toggleBtn !== null, "multi-version md shows Compare toggle");
  assert(fetchedUrls.some((u) => u.includes("/art-md1/2")), "loads v2 on open");
  assert(!fetchedUrls.some((u) => u.includes("/art-md1/1")), "does NOT fetch baseline v1 before Compare is toggled");

  // Toggle Compare ON -> lazily fetches v1 and shows diff
  await click(toggleBtn);
  assert(fetchedUrls.some((u) => u.includes("/art-md1/1")), "lazily fetches v1 when Compare enabled");
  assert(document.querySelector("[data-canvas-compare-strip]") !== null, "compare strip visible");
  assert(txt(document.querySelector("[data-canvas-compare-delta]")) === "+2/-1", `expected +2/-1 delta badge, got ${txt(document.querySelector("[data-canvas-compare-delta]"))}`);
  const diffEl = document.querySelector("[data-canvas-diff]");
  assert(diffEl !== null && txt(diffEl).includes("Target: $18k") && txt(diffEl).includes("Target: $10k"), "renders diff lines");

  // Switch to Split view
  const splitBtn = Array.from(document.querySelectorAll("[data-canvas-compare-strip] button")).find((b) => txt(b) === "Split");
  await click(splitBtn ?? null);
  assert(document.querySelector("[data-canvas-split]") !== null, "renders split comparison");

  // Ask to change while comparing seeds Comparing v1 → v2
  setComposerContent("conv-compare", "", []);
  const askBtn = Array.from(document.querySelectorAll(".cv-head button")).find((b) => txt(b) === "Ask to change");
  await click(askBtn ?? null);
  const refs = composerDraftState("conv-compare").refs;
  assert(refs.length === 1 && askLabel(refs[0]!).includes("Comparing v1 → v2"), `expected Comparing ref, got ${refs.map(askLabel).join(",")}`);

  // Multi-version HTML compare uses sandbox="" and referrerPolicy="no-referrer"
  await React.act(async () => {
    openArtifact({ id: "art-html1", kind: "html", title: "Promo Card", version: 2 });
  });
  await settle();
  await click(document.querySelector("[data-canvas-compare-toggle]"));
  const htmlSplit = document.querySelector("[data-canvas-html-split]");
  assert(htmlSplit !== null, "html compare renders split panes");
  const iframes = Array.from(htmlSplit.querySelectorAll("iframe"));
  assert(iframes.length === 2, "html compare renders two iframes");
  for (const frame of iframes) {
    assert(frame.getAttribute("sandbox") === "", "html compare iframe must keep sandbox=''");
    assert(frame.getAttribute("referrerpolicy") === "no-referrer" || frame.referrerPolicy === "no-referrer", "html compare iframe must enforce no-referrer");
  }

  // Multi-version Image compare shows image split
  await React.act(async () => {
    openArtifact({ id: "art-img1", kind: "image", title: "Hero Shot", version: 2 });
  });
  await settle();
  await click(document.querySelector("[data-canvas-compare-toggle]"));
  assert(document.querySelector("[data-canvas-image-split]") !== null, "image compare renders split panes");
  assert(document.querySelectorAll("[data-canvas-image-split] img").length === 2, "image compare renders two images");

  await React.act(async () => {
    root.unmount();
  });
  container.remove();
}

async function runBatchOverviewTests() {
  const safe1 = parseStagedRow({
    id: "safe_1",
    tool: "app_call",
    status: "pending",
    createdAt: 1_796_000_001_000,
    decidedAt: null,
    title: "Tag VIP customer",
    app: "CRM",
    target: { kind: "customer", label: "Acme Co" },
    changes_complete: true,
    changes: [{ field: "tier", label: "Tier", kind: "changed", before: "Standard", after: "VIP" }],
  })!;
  const ext2 = parseStagedRow({
    id: "ext_2",
    tool: "connected_effect",
    status: "pending",
    createdAt: 1_796_000_002_000,
    decidedAt: null,
    title: "Send renewal email to Acme",
    app: "Gmail",
    input: {
      slug: "gmail-send",
      toolkit: "gmail",
      account: "sales@acme.test",
      connection_id: "conn_1",
      effect: "send",
      args: JSON.stringify({ to: "renewals@acme.test", subject: "Renewal" }),
    },
    changes_complete: true,
    changes: [],
  })!;
  const safe3 = parseStagedRow({
    id: "safe_3",
    tool: "app_call",
    status: "pending",
    createdAt: 1_796_000_003_000,
    decidedAt: null,
    title: "Assign account manager",
    app: "CRM",
    target: { kind: "customer", label: "Beta Ltd" },
    changes_complete: true,
    changes: [{ field: "owner", label: "Owner", kind: "changed", before: "Unassigned", after: "Maya" }],
  })!;
  const conflict4 = parseStagedRow({
    id: "conflict_4",
    tool: "agent_knowledge_propose_write",
    status: "pending",
    createdAt: 1_796_000_004_000,
    decidedAt: null,
    title: "Overwrite pricing.md",
    changes_complete: true,
    changes: [{ field: "knowledge", label: "pricing.md", kind: "changed", before: "$49", after: "$59" }],
    input: { profile_id: "ap_1", filename: "pricing.md", content: "$59", before_content: "$49" },
  })!;
  const safe5 = parseStagedRow({
    id: "safe_5",
    tool: "cadence_cli",
    verb: "issue.set",
    status: "pending",
    createdAt: 1_796_000_005_000,
    decidedAt: null,
    title: "Set follow-up priority",
    app: "CRM",
    target: { kind: "deal", label: "Q4 Renewal" },
    changes_complete: true,
    changes: [{ field: "priority", label: "Priority", kind: "changed", before: "Normal", after: "High" }],
  })!;

  let rows: StagedWrite[] = [safe1, ext2, safe3, conflict4, safe5];
  const makeState = (): DecisionsState => ({
    phase: "ready",
    rows,
    pending: rows.filter((r) => r.status === "pending"),
    decided: rows.filter((r) => r.status !== "pending"),
    attempts: new Map(),
    externalApprovalReceipts: true,
    approvalRefresh: "idle",
    notice: null,
    failedUnseen: false,
  });

  const summaryDelta = summarizeWriteDelta(safe1, (s) => s);
  assert(summaryDelta.includes("CRM · Acme Co") && summaryDelta.includes("Tier → VIP"), `unexpected summary: ${summaryDelta}`);

  const partition = partitionGroupQueue(
    rows.map((r) => r.id),
    makeState(),
  );
  assert(partition.ready.map((i) => i.id).join(",") === "safe_1,safe_3,safe_5", "partition selects only safe pending writes");
  assert(partition.guarded.map((i) => i.id).join(",") === "ext_2,conflict_4", "partition guards external and knowledge conflict");

  let inFlight = 0;
  let maxInFlight = 0;
  const calls: Array<{ id: string; verb: Verb }> = [];
  let forceUnconfirmedOnId: string | null = null;

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const renderDrawer = (opts: {
    at?: number;
    readOnly?: boolean;
    initialView?: "single" | "overview";
    onAt?: (idx: number) => void;
  }) => {
    const store: DecisionsStore = {
      ...createDecisionsStore(null),
      subscribe: () => () => {},
      currentDecisions: makeState,
      decide: async (id, verb) => {
        inFlight += 1;
        maxInFlight = Math.max(maxInFlight, inFlight);
        calls.push({ id, verb });
        await Promise.resolve();
        inFlight -= 1;
        if (forceUnconfirmedOnId === id) return "unconfirmed" as DecideResult;
        rows = rows.map((r) =>
          r.id === id ? { ...r, status: verb === "approve" ? "approved" : "denied", decidedAt: Date.now() } : r,
        );
        return "decided";
      },
      checkDecision: async () => "decided",
    };

    let currentAt = opts.at ?? 0;
    const renderAt = () =>
      React.createElement(
        EnsureLocaleProvider,
        null,
        React.createElement(StagedWriteDetail, {
          decisions: makeState(),
          store,
          queue: rows.map((r) => r.id),
          at: currentAt,
          readOnly: opts.readOnly ?? false,
          home: true,
          initialView: opts.initialView,
          onAt: (next) => {
            currentAt = next;
            opts.onAt?.(next);
          },
          onClose: () => {},
        }),
      );
    return { renderAt };
  };

  // Default initialView="single" keeps backward compatibility
  await React.act(async () => {
    root.render(renderDrawer({}).renderAt());
  });
  assert(document.querySelector("[data-batch-overview]") === null, "default initialView='single' does not render overview");
  assert(txt(document.querySelector('[data-drawer="staged"]')).includes("1 of 5"), "default single view renders queue counter");

  // Open in Overview mode
  let jumpedTo = -1;
  const overviewHarness = renderDrawer({
    initialView: "overview",
    onAt: (idx) => {
      jumpedTo = idx;
    },
  });
  await React.act(async () => {
    root.render(overviewHarness.renderAt());
  });
  const readySec = document.querySelector("[data-batch-ready]");
  const lockedSec = document.querySelector("[data-batch-locked]");
  assert(readySec !== null && lockedSec !== null, "overview renders both Ready and Locked sections");
  assert(readySec.querySelectorAll("[data-batch-row]").length === 3, "Ready section lists 3 safe items");
  assert(lockedSec.querySelectorAll("[data-batch-guard]").length === 2, "Locked section lists 2 guarded items");
  assert(txt(document.querySelector("[data-batch-apply]")) === "Apply 3 selected", "all 3 ready items checked by default");

  // Uncheck safe_3 -> footer updates to Apply 2 selected
  const safe3Check = document.querySelector('[data-batch-row="safe_3"] input[type="checkbox"]') as HTMLInputElement | null;
  await click(safe3Check);
  assert(txt(document.querySelector("[data-batch-apply]")) === "Apply 2 selected", "unchecking updates selection count");

  // Click Apply 2 selected -> sequential store.decide on safe_1 & safe_5 only, fail-fast on unconfirmed!
  forceUnconfirmedOnId = "safe_5";
  await click(document.querySelector("[data-batch-apply]"));
  await React.act(async () => {
    root.render(overviewHarness.renderAt());
  });
  assert(maxInFlight === 1, "batch execution is strictly sequential");
  assert(calls.length === 2 && calls[0]?.id === "safe_1" && calls[1]?.id === "safe_5", "executes only checked items in order");
  assert(!calls.some((c) => c.id === "safe_3" || c.id === "ext_2" || c.id === "conflict_4"), "never submits unchecked or guarded items");
  const progText = txt(document.querySelector("[data-batch-progress]"));
  assert(progText.includes("Stopped"), `expected fail-fast stop notice, got: ${progText}`);

  // Clicking Review › on conflict_4 jumps to index 3 and opens single-item knowledge conflict view
  await click(document.querySelector('[data-batch-review-item="conflict_4"]'));
  assert(jumpedTo === 3, `expected jump to index 3, got ${jumpedTo}`);
  assert(document.querySelector("[data-batch-overview]") === null, "Review › switches out of overview to single view");

  // Returning via Group summary toggle restores overview
  const groupSummaryBtn = document.querySelector('[data-batch-view="overview"]');
  await click(groupSummaryBtn);
  assert(document.querySelector("[data-batch-overview]") !== null, "Group summary button returns to overview");

  // Read-only safety check: Apply & Decline disabled and never call store.decide
  calls.length = 0;
  rows = [safe1, safe3, safe5].map((r) => ({ ...r, status: "pending" as const, decidedAt: null }));
  const roHarness = renderDrawer({ initialView: "overview", readOnly: true });
  await React.act(async () => {
    root.render(roHarness.renderAt());
  });
  const applyRo = document.querySelector("[data-batch-apply]") as HTMLButtonElement | null;
  const declineRo = document.querySelector("[data-batch-decline]") as HTMLButtonElement | null;
  assert(applyRo?.disabled === true && declineRo?.disabled === true, "read-only disables batch Apply and Decline buttons");
  await click(applyRo);
  assert(calls.length === 0, "read-only cannot trigger batch mutation");

  await React.act(async () => {
    root.unmount();
  });
  container.remove();
}

async function main() {
  await runUnitTests();
  await runCanvasCompareTests();
  await runBatchOverviewTests();
  console.log("pillar4ForkingReality: OK");
  process.exit(0);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
