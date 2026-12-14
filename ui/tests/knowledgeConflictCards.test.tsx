import { Window } from "happy-dom";

declare const process: { exit(code?: number): never };

const win = new Window({ url: "http://127.0.0.1/" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
  HTMLTextAreaElement: win.HTMLTextAreaElement,
  HTMLInputElement: win.HTMLInputElement,
  HTMLSelectElement: win.HTMLSelectElement,
  HTMLDetailsElement: win.HTMLDetailsElement,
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
import AssistantMemoryTab from "../src/features/agents/AssistantMemoryTab";
import StagedWriteDetail from "../src/features/decisions/StagedWriteDetail";
import { createDecisionsStore } from "../src/features/decisions/useDecisions";
import { knowledgeConflictChange, parseStagedRow } from "../src/features/decisions/stagedWrite";
import { TurnStagedCards } from "../src/features/home/TurnRichCards";
import { EnsureLocaleProvider, translateUiText } from "../src/lib/locale";
import { StagedSourceContext } from "../src/ui/StagedChip";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

const text = (el: Element | null | undefined): string => (el?.textContent ?? "").replace(/\s+/g, " ").trim();

const LABELS = [
  "Knowledge conflict comparison",
  "Knowledge conflict detected — compare versions before overwriting",
  "Current version (Keep Old)",
  "Proposed update (Keep New)",
  "Keep New (Approve)",
  "Keep Old (Deny)",
  "When supported by the board, approving archives the superseded snapshot in .trash/ (30-day recovery window in Wiki Trash).",
  "Superseded version archived to Trash for 30 days:",
  "Open Wiki Trash",
  "Staged knowledge conflict",
  "Superseded snapshot archived in .trash/ when supported (30-day recovery)",
  "Compare & resolve",
];

async function main() {
  for (const label of LABELS) {
    assert(translateUiText(label, "zh-TW") !== label, `zh-TW missing for: ${label}`);
  }

  const updateRowRaw = {
    id: "aa112233445566778899aabbccddeeff",
    tool: "agent_knowledge_propose_write",
    status: "pending",
    createdAt: 1_796_687_749_621,
    decidedAt: null,
    title: "Update knowledge: @support/hours.md",
    changes_complete: true,
    proposer: { scope: "personal", label: "Nova" },
    changes: [
      {
        field: "knowledge",
        label: "hours.md",
        kind: "changed",
        before: "# Hours\nMon-Fri 09:00-17:00 HKT",
        after: "# Hours\nMon-Fri 08:00-20:00 HKT",
      },
    ],
    input: {
      profile_id: "ap_support1234",
      profile_name: "support",
      filename: "hours.md",
      content: "# Hours\nMon-Fri 08:00-20:00 HKT",
      expected_rev: "rev_hours_1",
      before_content: "# Hours\nMon-Fri 09:00-17:00 HKT",
    },
  };

  const pendingUpdate = parseStagedRow(updateRowRaw);
  assert(pendingUpdate !== null, "parses pending agent_knowledge_propose_write update");
  const conflict = knowledgeConflictChange(pendingUpdate);
  assert(
    conflict !== null && conflict.filename === "hours.md" && conflict.before.includes("09:00-17:00") && conflict.after.includes("08:00-20:00"),
    "extracts conflict before/after for update-mode knowledge proposal",
  );

  const appliedWithTrash = parseStagedRow({
    ...updateRowRaw,
    id: "bb112233445566778899aabbccddeeff",
    status: "approved",
    decidedAt: 1_796_687_800_000,
    result: {
      ok: true,
      archived_trash: ".trash/1796687800000-1a2b3c4d/agents/ap_support1234/knowledge/hours.md",
    },
  });
  assert(
    appliedWithTrash?.result?.archivedTrash === ".trash/1796687800000-1a2b3c4d/agents/ap_support1234/knowledge/hours.md",
    "parses valid .trash/ archived_trash receipt",
  );
  const ignoredBadTrash = parseStagedRow({
    ...updateRowRaw,
    id: "cc112233445566778899aabbccddeeff",
    status: "approved",
    result: { ok: true, archived_trash: "../etc/passwd" },
  });
  assert(ignoredBadTrash?.result?.archivedTrash === undefined, "ignores non-.trash archived_trash path");

  const ignoredTraversalTrash = parseStagedRow({
    ...updateRowRaw,
    id: "dd112233445566778899aabbccddeeff",
    status: "approved",
    result: { ok: true, archived_trash: ".trash/../etc/passwd" },
  });
  assert(
    ignoredTraversalTrash?.result?.archivedTrash === undefined,
    "ignores traversal .trash/../etc/passwd archived_trash path",
  );

  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const store = createDecisionsStore(null);
  const requestedReviewIds: string[] = [];
  const snap = {
    phase: "ready" as const,
    rows: [pendingUpdate, appliedWithTrash!],
    pending: [pendingUpdate],
    decided: [appliedWithTrash!],
    attempts: new Map(),
    externalApprovalReceipts: false,
    approvalRefresh: "idle" as const,
    notice: null,
    failedUnseen: false,
  };
  const source = {
    subscribe: () => () => {},
    currentDecisions: () => snap,
    requestReview: (id: string) => {
      requestedReviewIds.push(id);
    },
    checkDecision: async () => "decided" as const,
  };

  // 1. StagedWriteDetail renders side-by-side comparison card, Keep New / Keep Old buttons, and Trash link
  await React.act(async () => {
    root.render(
      React.createElement(
        EnsureLocaleProvider,
        null,
        React.createElement(StagedWriteDetail, {
          decisions: snap,
          store,
          queue: [pendingUpdate.id, appliedWithTrash!.id],
          at: 0,
          readOnly: false,
          onAt: () => {},
          onClose: () => {},
        }),
      ),
    );
  });
  const drawer = () => document.querySelector('[data-drawer="staged"]') ?? document.body;
  assert(drawer().querySelector(`[data-knowledge-conflict-card="${pendingUpdate.id}"]`) !== null, "renders KnowledgeConflictCard in StagedWriteDetail");
  assert(text(drawer()).includes("Keep New (Approve)") && text(drawer()).includes("Keep Old (Deny)"), "labels decision buttons Keep New / Keep Old");
  assert(drawer().querySelector('a[href="/wiki/trash"]') !== null, "links to /wiki/trash");

  // Applied view shows archived .trash/ path receipt
  await React.act(async () => {
    root.render(
      React.createElement(
        EnsureLocaleProvider,
        null,
        React.createElement(StagedWriteDetail, {
          decisions: snap,
          store,
          queue: [pendingUpdate.id, appliedWithTrash!.id],
          at: 1,
          readOnly: false,
          onAt: () => {},
          onClose: () => {},
        }),
      ),
    );
  });
  assert(drawer().querySelector("[data-archived-trash]") !== null, "shows archived_trash receipt on applied card");
  assert(text(drawer()).includes(".trash/1796687800000-1a2b3c4d/agents/ap_support1234/knowledge/hours.md"), "renders exact archived path");

  // 2. TurnStagedCards renders compact conflict preview
  await React.act(async () => {
    root.render(
      React.createElement(
        EnsureLocaleProvider,
        null,
        React.createElement(
          StagedSourceContext.Provider,
          { value: source },
          React.createElement(TurnStagedCards, {
            density: "full",
            toolEntries: [
              {
                seq: 1,
                role: "agent",
                kind: "tool_result",
                text: JSON.stringify({ staged: true, action_id: pendingUpdate.id }),
              },
            ],
          }),
        ),
      ),
    );
  });
  assert(host.querySelector(`[data-knowledge-conflict-compact="${pendingUpdate.id}"]`) !== null, "renders compact KnowledgeConflictCard in TurnStagedCards");

  // 3. AssistantMemoryTab surfaces pending staged knowledge conflict cards and invokes requestReview
  const originalFetch = globalThis.fetch;
  let resolveFetch!: () => void;
  const fetchDone = new Promise<void>((resolve) => {
    resolveFetch = resolve;
  });
  globalThis.fetch = (async () => {
    resolveFetch();
    return new Response(
      JSON.stringify({
        files: [{ target: "MEMORY.md", text: "# Memory\n", sha: "sha_mem", line_count: 1, cap: 200 }],
        topics: [],
        history: [],
      }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  }) as typeof fetch;

  try {
    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(
            StagedSourceContext.Provider,
            { value: source },
            React.createElement(AssistantMemoryTab, { writable: true, onToast: () => {} }),
          ),
        ),
      );
    });
    await React.act(async () => {
      await fetchDone;
      await Promise.resolve();
      await Promise.resolve();
    });
    const stagedSection = host.querySelector(`[data-staged-knowledge-conflict="${pendingUpdate.id}"]`);
    assert(stagedSection !== null, "AssistantMemoryTab surfaces pending staged knowledge conflict");
    const resolveBtn = stagedSection.querySelector("button") as HTMLButtonElement | null;
    assert(resolveBtn !== null, "renders Compare & resolve button");
    await React.act(async () => {
      resolveBtn.click();
    });
    assert(requestedReviewIds.includes(pendingUpdate.id), "Compare & resolve opens review card for staged knowledge conflict");
  } finally {
    globalThis.fetch = originalFetch;
    await React.act(async () => {
      root.unmount();
    });
    host.remove();
  }

  console.log("knowledge conflict card checks passed");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
